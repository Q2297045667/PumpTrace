use super::{
    Transfer, WriteOutcome,
    checkpoint::Budget,
    custody,
    endpoint::{rebase, write_all},
};
use crate::{
    Trace, now,
    rollback::{Outcome, Skipped},
    warn,
};
use anyhow::Result;
use pumpkin_plugin_api::Server;

impl Transfer {
    pub async fn apply(
        self,
        trace: &Trace,
        server: &Server,
        source: Option<i64>,
        operator: &str,
        owner: &str,
    ) -> Result<Outcome> {
        if custody::cross_player(self.slots.keys().map(|(store, _)| store)) {
            return self
                .apply_personal(trace, server, source, operator, owner)
                .await;
        }
        let batch =
            trace
                .lock()
                .db
                .begin(now(), operator, owner, source, self.ids.iter().copied())?;
        self.execute(trace, server, source, batch).await
    }

    async fn apply_personal(
        &self,
        trace: &Trace,
        server: &Server,
        source: Option<i64>,
        operator: &str,
        owner: &str,
    ) -> Result<Outcome> {
        let Some(mut updates) = self.prepare(trace, server, source, None).await? else {
            return Ok(Outcome::Conflict);
        };
        let token = crate::new_uuid();
        custody::seal(&mut updates, &token).await?;
        if let Err(error) = Budget::new().reserve(&updates, &token).await {
            warn(format!("transfer replay validation failed: {error:#}"));
            return Ok(Outcome::Conflict);
        }
        let batch = {
            let mut rt = trace.lock();
            if !self.current(&rt, source, None)? {
                return Ok(Outcome::Conflict);
            }
            rt.tracker.replay.extend(updates.keys().cloned());
            // The batch and every participant become recoverable together.
            let started = rt
                .db
                .begin_replay(now(), operator, owner, source, &self.ids, &token);
            if started.is_err() {
                rt.recover_later(updates.keys());
            }
            started?
        };
        let count = self.ids.len();
        let results = self.ids.iter().map(|&id| (id, true)).collect::<Vec<_>>();
        let result = async {
            custody::exchange(
                trace,
                server,
                std::slice::from_ref(&updates),
                &[token],
                custody::Decision::Replay(batch),
            )
            .await?;
            trace.lock().db.finish(batch, source, &results)
        }
        .await;
        let mut rt = trace.lock();
        if let Err(error) = &result {
            warn(format!("transfer batch #{batch} interrupted: {error:#}"));
            rt.recover_later(updates.keys());
        }
        rebase(&mut rt, updates, result.is_ok());
        let (done, pending) = if result.is_ok() {
            (count, 0)
        } else {
            (0, count)
        };
        Ok(Outcome::Applied(batch, done, Skipped::default(), pending))
    }

    fn begin_replay(&self, trace: &Trace, source: Option<i64>, batch: i64) -> Result<bool> {
        let mut rt = trace.lock();
        if !self.current(&rt, source, Some(batch))? {
            return Ok(false);
        }
        rt.tracker
            .replay
            .extend(self.slots.keys().map(|(s, _)| s.clone()));
        Ok(true)
    }

    pub(crate) async fn write(
        &self,
        trace: &Trace,
        server: &Server,
        source: Option<i64>,
        batch: i64,
        guard: impl FnOnce() -> Result<bool>,
    ) -> Result<WriteOutcome> {
        if let Some(updates) = self.prepare(trace, server, source, Some(batch)).await?
            && guard()?
            && self.begin_replay(trace, source, batch)?
        {
            let outcome = write_all(trace, server, &updates).await;
            let mut rt = trace.lock();
            rebase(&mut rt, updates, outcome.is_ok());
            rt.tracker.replay.clear();
            if let Err(error) = outcome {
                // The host cannot atomically commit multiple inventories. Leave all
                // members pending so another command cannot retry a partial transfer.
                warn(format!("batch #{batch} requires manual review: {error:#}"));
                return Ok(WriteOutcome::Pending);
            }
            Ok(WriteOutcome::Complete)
        } else {
            Ok(WriteOutcome::Conflict)
        }
    }

    pub(super) async fn execute(
        self,
        trace: &Trace,
        server: &Server,
        source: Option<i64>,
        batch: i64,
    ) -> Result<Outcome> {
        let count = self.ids.len();
        let mut skipped = Skipped::default();
        let success = match self
            .write(trace, server, source, batch, || Ok(true))
            .await?
        {
            WriteOutcome::Complete => true,
            WriteOutcome::Conflict => {
                skipped.conflict = count;
                false
            }
            WriteOutcome::Pending => return Ok(Outcome::Applied(batch, 0, skipped, count)),
        };
        let results = self
            .ids
            .iter()
            .copied()
            .map(|id| (id, success))
            .collect::<Vec<_>>();
        trace.lock().db.finish(batch, source, &results)?;
        Ok(Outcome::Applied(
            batch,
            if success { count } else { 0 },
            skipped,
            0,
        ))
    }
}
