use super::{Transfer, endpoint::same_session};
use crate::{
    Trace, items, now, player_id,
    rollback::{Applying, Outcome},
    storage::Store,
    warn,
};
use anyhow::{Context, Result};
use pumpkin_plugin_api::{Player, Server, uuid};

impl Transfer {
    pub fn offline(&self, server: &Server) -> Option<String> {
        self.slots.keys().find_map(|(store, _)| match store {
            Store::Player(id) | Store::Ender(id)
                if server.get_player_by_uuid(uuid::parse(id)?).is_none() =>
            {
                Some(id.clone())
            }
            _ => None,
        })
    }

    pub fn can_queue(&self, trace: &Trace, source: Option<i64>, id: &str) -> Result<bool> {
        // A batch may require multiple stores, never two independent login sessions.
        if self
            .slots
            .keys()
            .any(|(s, _)| matches!(s, Store::Player(owner) | Store::Ender(owner) if owner != id))
        {
            return Ok(false);
        }
        let rt = trace.lock();
        Ok(self.current(&rt, source, None)?
            && rt.db.waiting(id)?.is_none()
            && !rt.db.offline_pending(id)?)
    }

    pub fn enqueue(
        self,
        trace: &Trace,
        server: &Server,
        source: Option<i64>,
        operator: &str,
        owner: &str,
        id: &str,
    ) -> Result<Outcome> {
        if self.offline(server).as_deref() != Some(id) || !self.can_queue(trace, source, id)? {
            return Ok(Outcome::Conflict);
        }
        let batch =
            trace
                .lock()
                .db
                .enqueue(now(), operator, owner, source, self.ids.into_iter(), id)?;
        Ok(Outcome::Queued(batch))
    }
}

impl Trace {
    pub async fn process_queue(&self, server: &Server, p: &Player) -> Result<()> {
        let id = player_id(p);
        if !same_session(server, p) {
            return Ok(());
        }
        {
            let mut rt = self.lock();
            if rt.capture.failed {
                rt.tracker.check_login.insert(id);
                return Ok(());
            }
        }
        if self.recover_on_login(&id) {
            return Ok(());
        }
        self.apply_offline(server, p).await?;
        let dead = items::dead(p);
        let (batch, source, transfer) = {
            let mut rt = self.lock();
            let Some(batch) = rt.db.waiting(&id)? else {
                return Ok(());
            };
            // A player can log in on the death screen. Respawning may clear
            // their slots again, so leave the durable queue untouched until then.
            if rt.applying || dead {
                rt.tracker.check_login.insert(id);
                return Ok(());
            }
            let (source, rows) = rt.db.queued_edits(batch)?;
            let transfer =
                Transfer::new(rows, source.is_some()).context("invalid queued item transfer")?;
            // Removing the queue entry first makes a crash a pending review, never a retry.
            if !rt.db.claim(batch, &id)? {
                return Ok(());
            }
            rt.applying = true;
            (batch, source, transfer)
        };
        let _guard = Applying(self);
        let result = transfer.execute(self, server, source, batch).await?;
        if !matches!(result, Outcome::Applied(_, n, _, 0) if n > 0) {
            warn(format!(
                "offline batch #{batch} was not completed, check /pt batches"
            ));
        }
        Ok(())
    }
}
