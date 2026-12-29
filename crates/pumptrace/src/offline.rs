//! Offline requests must match the exact snapshot captured on logout.
mod apply;
mod queue;

use crate::{
    Trace,
    commands::protected,
    items::{self, Slots},
    now, player_id, warn, world_key,
};
use anyhow::Result;
use pumpkin_plugin_api::Player;
use serde::{Deserialize, Serialize};

pub(crate) const MAX_PROFILE_BYTES: usize = 4 * 1024 * 1024;

pub(crate) struct Intent {
    pub(crate) actor: String,
    pub(crate) actor_id: String,
    pub(crate) ender: bool,
    pub(crate) desired: Slots,
    pub(crate) revision: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    pub id: String,
    pub name: String,
    pub world: String,
    pub time: i64,
    pub inventory: Slots,
    pub ender: Slots,
    pub protected: bool,
    #[serde(skip)]
    pub(crate) revision: i64,
}

impl Profile {
    pub(crate) fn slots(&self, ender: bool) -> &Slots {
        if ender { &self.ender } else { &self.inventory }
    }

    pub(crate) fn allows(&self, ender: bool, after: &Slots) -> bool {
        let before = self.slots(ender);
        let valid = if ender {
            before.len() == after.len()
        } else {
            items::valid_player_slots(before, after)
        };
        if !valid {
            return false;
        }

        before != after && (after.iter().all(Option::is_none) || items::same_totals(before, after))
    }
}

impl Trace {
    pub(crate) async fn remember(&self, p: &Player) {
        // Never replace a logout snapshot with temporary transfer receipts.
        if self.lock().tracker.replaying(&player_id(p), &[]) {
            return;
        }
        if let Err(error) = self.capture_profile(p).await {
            let mut rt = self.lock();
            rt.capture.lost.inventory += 1;
            // There is no durable revision change to invalidate outstanding clear codes.
            rt.clearing.clear();
            drop(rt);
            warn(format!("logout snapshot failed: {error:#}"));
        }
    }

    async fn capture_profile(&self, p: &Player) -> Result<()> {
        let inventory = items::player(p);
        let ender = items::ender(p);
        let profile = Profile {
            id: player_id(p),
            name: p.get_name(),
            world: world_key(&p.get_world()),
            time: now(),
            revision: 0,
            protected: protected(p),
            inventory: inventory.encode().await?,
            ender: ender.encode().await?,
        };
        self.lock().save_profile(&profile)
    }

    pub(crate) fn offline(&self, target: &str) -> Result<Option<Profile>> {
        let rt = self.lock();
        if rt.profile_pending(target) {
            return Ok(None);
        }
        rt.db.profile(target)
    }

    pub(crate) fn offline_pending(&self, id: &str) -> Result<bool> {
        self.lock().db.offline_pending(id)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::Profile;
    use crate::items;
    use crate::storage::Journal;
    use anyhow::Result;
    use std::path::Path;

    #[test]
    fn stale_snapshots_grants_and_double_claims_are_refused() -> Result<()> {
        let db = Journal::open(Path::new(":memory:"))?;
        exercise(&db)
    }

    pub(crate) fn exercise(db: &Journal) -> Result<()> {
        let mut profile = Profile {
            id: "00552233-4455-6677-8899-aabbccddeeff".into(),
            name: "离线Alex".into(),
            world: "test".into(),
            time: 100,
            inventory: vec![None; items::CURSOR + 1],
            ender: vec![None; 27],
            protected: false,
            revision: 0,
        };
        profile.inventory[0] = Some(serde_json::from_str(
            r#"{"name":"minecraft:diamond","count":3}"#,
        )?);
        db.remember_profile(&profile)?;
        let stale = db
            .profile("离线Alex")?
            .ok_or_else(|| anyhow::anyhow!("missing snapshot"))?;
        db.remember_profile(&profile)?;
        let mut after = profile.inventory.clone();
        after.swap(0, 3);
        assert!(!db.schedule(&stale, false, &after, "Op", "op")?);
        let current = db
            .profile(&profile.id)?
            .ok_or_else(|| anyhow::anyhow!("missing current snapshot"))?;
        after[0] = after[3].clone();
        assert!(!db.schedule(&current, false, &after, "Op", "op")?);
        after[0] = None;
        assert!(db.schedule(&current, false, &after, "Op", "op")?);
        assert!(!db.schedule(&current, false, &after, "Other", "other")?);
        let intent = db
            .intent(&profile.id)?
            .ok_or_else(|| anyhow::anyhow!("missing intent"))?;
        assert_eq!(intent.desired, after);
        assert!(db.claim_intent(&profile.id, &intent)?);
        assert!(!db.claim_intent(&profile.id, &intent)?);
        Ok(())
    }
}
