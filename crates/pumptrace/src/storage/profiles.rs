use super::{Journal, params};
use crate::{
    items,
    offline::{MAX_PROFILE_BYTES, Profile},
};
use anyhow::{Result, ensure};

impl Journal {
    pub(crate) fn remember_profile(&self, p: &Profile) -> Result<()> {
        let inventory = serde_json::to_string(&p.inventory)?;
        let ender = serde_json::to_string(&p.ender)?;
        ensure!(
            inventory.len() + ender.len() <= MAX_PROFILE_BYTES,
            "logout inventory exceeds 4 MiB"
        );
        let tx = self.0.transaction()?;
        let revision = tx.reserve("profiles", 1)?;
        // Preserve the original baseline if the player leaves on the death screen.
        if self.offline_pending(&p.id)? {
            return Ok(());
        }
        tx.upsert_profile(params![
            p.id,
            p.name,
            p.world,
            p.time,
            revision,
            p.protected,
            inventory,
            ender
        ])?;
        tx.commit()
    }

    pub(crate) fn profile(&self, target: &str) -> Result<Option<Profile>> {
        let predicate = if crate::filter::is_uuid(target) {
            "uuid=?"
        } else {
            "lower(name)=?"
        };
        let rows = self.0.query(
            &format!(
                "SELECT uuid,name,world,captured,revision,protected,inventory,ender
                 FROM profiles WHERE {predicate} LIMIT 2"
            ),
            params![target.to_ascii_lowercase()],
        )?;
        // Names can be reused. Force an explicit UUID when a name is ambiguous.
        let [row] = rows.as_slice() else {
            return Ok(None);
        };
        let inventory = row.text(6)?;
        let ender = row.text(7)?;
        ensure!(
            inventory.len() + ender.len() <= MAX_PROFILE_BYTES,
            "invalid inventory snapshot"
        );
        let profile = Profile {
            id: row.get(0)?,
            name: row.get(1)?,
            world: row.get(2)?,
            time: row.get(3)?,
            revision: row.get(4)?,
            protected: row.get(5)?,
            inventory: serde_json::from_str(inventory)?,
            ender: serde_json::from_str(ender)?,
        };
        ensure!(
            profile.inventory.len() == items::CURSOR + 1
                && (1..=256).contains(&profile.ender.len()),
            "invalid inventory length"
        );
        Ok(Some(profile))
    }
}
