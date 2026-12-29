//! Deferred logout snapshots update only the profile table. No inventory operations run here.
use super::{Backlog, MAX_FILE_BYTES, MAX_FILES};
use crate::{
    filter::is_uuid,
    items,
    offline::{MAX_PROFILE_BYTES, Profile},
    storage::Journal,
    warn,
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

impl Backlog {
    fn profile_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{}_{id}.profile", self.database))
    }

    pub(super) fn open_profile(&mut self, path: &Path) -> Result<()> {
        let (database, id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.split_once('_'))
            .context("invalid pending profile name")?;
        ensure!(
            database == self.database,
            "pending profile belongs to a different database"
        );
        ensure!(
            self.files.len() + self.profiles.len() < MAX_FILES,
            "too many pending files"
        );
        ensure!(
            is_uuid(id) && self.profiles.insert(id.to_owned()),
            "invalid pending profile UUID"
        );
        self.count += 1;
        Ok(())
    }

    fn read_profile(&self, id: &str) -> Result<Profile> {
        let mut bytes = Vec::new();
        let limit = MAX_FILE_BYTES.min(MAX_PROFILE_BYTES as u64);
        fs::File::open(self.profile_path(id))?
            .take(limit + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= limit, "pending profile too large");
        let p: Profile = serde_json::from_slice(&bytes)?;
        ensure!(
            p.id == id
                && p.inventory.len() == items::CURSOR + 1
                && (1..=256).contains(&p.ender.len()),
            "invalid pending profile"
        );
        Ok(p)
    }

    fn store_profile(&mut self, p: &Profile) -> Result<()> {
        ensure!(is_uuid(&p.id), "invalid profile UUID");
        if self.profiles.contains(&p.id) {
            if self.read_profile(&p.id)?.time > p.time {
                return Ok(());
            }
        } else {
            ensure!(
                self.files.len() + self.profiles.len() < MAX_FILES,
                "pending storage full"
            );
        }
        let bytes = serde_json::to_vec(p)?;
        ensure!(
            bytes.len() as u64 <= MAX_FILE_BYTES.min(MAX_PROFILE_BYTES as u64),
            "pending profile too large"
        );
        let temp = self.dir.join("profile.part");
        let mut out = fs::File::create(&temp)?;
        out.write_all(&bytes)?;
        out.sync_all()?;
        drop(out);
        fs::rename(temp, self.profile_path(&p.id))?;
        if self.profiles.insert(p.id.clone()) {
            self.count += 1;
        }
        Ok(())
    }

    pub(super) fn recover_profile(&mut self, db: &Journal) -> Result<()> {
        let Some(id) = self.profiles.first() else {
            return Ok(());
        };
        let profile = self.read_profile(id)?;
        // Two logouts in the same second can be identical. Invalidate old clear codes
        // even if a crash after COMMIT occasionally costs an extra revision.
        if db
            .profile(id)?
            .is_none_or(|saved| saved.time <= profile.time)
        {
            db.remember_profile(&profile)?;
        }
        fs::remove_file(self.profile_path(id))?;
        self.profiles.pop_first();
        self.count -= 1;
        Ok(())
    }
}

impl crate::Runtime {
    pub(crate) fn profile_pending(&self, target: &str) -> bool {
        let profiles = &self.capture.disk.profiles;
        // An unsaved logout may have reused a name still attached to an older UUID.
        !profiles.is_empty()
            && (!is_uuid(target) || profiles.contains(&target.to_ascii_lowercase()))
    }

    pub(crate) fn save_profile(&mut self, profile: &Profile) -> Result<()> {
        let capture = &mut self.capture;
        if capture.retry_ticks == 0 && capture.disk.profiles.is_empty() {
            match self.db.remember_profile(profile) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    capture.writes.failures = capture.writes.failures.saturating_add(1);
                    warn(format!("deferring logout snapshot: {error:#}"));
                }
            }
        }
        capture.disk.store_profile(profile)?;
        capture.failed = true;
        let (ready, pending) = capture.backlog();
        capture.writes.peak = capture.writes.peak.max(ready + pending);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_recovers_the_latest_logout_and_invalidates_stale_revisions() -> Result<()> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("profile-test-{}", std::process::id()));
        let identity = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let mut p = Profile {
            id: "11111111-1111-4111-8111-111111111111".into(),
            name: "Alex".into(),
            world: "world".into(),
            time: 100,
            revision: 0,
            protected: false,
            inventory: vec![None; items::CURSOR + 1],
            ender: vec![None; 27],
        };
        let db = Journal::open(Path::new(":memory:"))?;
        let mut disk = Backlog::open(&dir, identity.into())?;
        disk.store_profile(&p)?;
        p.inventory[0] = Some(serde_json::from_str(
            r#"{"name":"minecraft:diamond","count":7}"#,
        )?);
        disk.store_profile(&p)?;
        assert_eq!(disk.count, 1);
        drop(disk);
        assert!(Backlog::open(&dir, p.id.clone()).is_err());
        let mut disk = Backlog::open(&dir, identity.into())?;
        disk.recover_profile(&db)?;
        assert_eq!(disk.count, 0);
        let saved = db.profile("Alex")?.context("missing profile")?;
        assert_eq!(saved.inventory, p.inventory);

        // Another session may have closed in the same second with identical items.
        disk.store_profile(&p)?;
        disk.recover_profile(&db)?;
        assert!(db.profile("Alex")?.context("missing profile")?.revision > saved.revision);
        let cleared = vec![None; items::CURSOR + 1];
        assert!(!db.schedule(&saved, false, &cleared, "Op", "op")?);

        disk.store_profile(&p)?;
        p.time += 1;
        p.inventory.swap(0, 2);
        db.remember_profile(&p)?;
        disk.recover_profile(&db)?;
        assert_eq!(
            db.profile("Alex")?.context("missing profile")?.inventory,
            p.inventory
        );
        assert_eq!(db.stats()?, (0, 0, 0, 0));
        fs::remove_dir(disk.dir)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
