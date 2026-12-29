//! Offline edits are claimed once against the saved inventory revision.
use super::{Journal, params};
use crate::{
    items::{self, Slots},
    offline::{Intent, MAX_PROFILE_BYTES, Profile},
};
use anyhow::{Result, ensure};

impl Journal {
    pub(crate) fn offline_pending(&self, id: &str) -> Result<bool> {
        self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM offline_changes WHERE uuid=?)",
            params![id],
            |r| r.get(0),
        )
    }

    pub(crate) fn schedule(
        &self,
        p: &Profile,
        ender: bool,
        after: &Slots,
        actor: &str,
        actor_id: &str,
    ) -> Result<bool> {
        if !p.allows(ender, after) {
            return Ok(false);
        }
        let data = serde_json::to_string(after)?;
        ensure!(
            data.len() <= MAX_PROFILE_BYTES,
            "queued inventory too large"
        );
        let tx = self.0.transaction()?;
        if self.waiting(&p.id)?.is_some()
            || self.offline_pending(&p.id)?
            || self.pending_store(&items::store(ender, &p.id))?
        {
            return Ok(false);
        }
        let queued = tx.execute(
            "INSERT INTO offline_changes(uuid,revision,actor,actor_uuid,ender,desired)
             SELECT uuid,revision,?,?,?,? FROM profiles WHERE uuid=? AND revision=?",
            params![actor, actor_id, ender, data, p.id, p.revision],
        )? == 1;
        tx.commit()?;
        Ok(queued)
    }

    pub(crate) fn intent(&self, id: &str) -> Result<Option<Intent>> {
        self.0.optional(
            "SELECT actor,actor_uuid,ender,desired,revision FROM offline_changes WHERE uuid=?",
            params![id],
            |r| {
                let data = r.text(3)?;
                ensure!(data.len() <= MAX_PROFILE_BYTES, "invalid queued inventory");
                Ok(Intent {
                    actor: r.get(0)?,
                    actor_id: r.get(1)?,
                    ender: r.get(2)?,
                    desired: serde_json::from_str(data)?,
                    revision: r.get(4)?,
                })
            },
        )
    }

    pub(crate) fn claim_intent(&self, id: &str, i: &Intent) -> Result<bool> {
        Ok(self.0.execute(
            "DELETE FROM offline_changes WHERE uuid=? AND revision=? AND actor_uuid=?
               AND ender=? AND desired=?",
            params![
                id,
                i.revision,
                i.actor_id,
                i.ender,
                serde_json::to_string(&i.desired)?
            ],
        )? == 1)
    }
}
