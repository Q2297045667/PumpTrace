use super::{Outcome, Plan, Skipped, Targets};
use crate::{Trace, transfer::WriteOutcome, unique_worlds};
use anyhow::Result;
use pumpkin_plugin_api::Server;

impl Trace {
    pub async fn apply(
        &self,
        server: &Server,
        plan: Plan,
        operator: &str,
        owner: &str,
    ) -> Result<Outcome> {
        let targets = match plan.targets {
            Targets::Blocks(blocks) => blocks,
            Targets::Purge(purge) => {
                return Ok(Outcome::Purged(purge.execute(&mut self.lock().db)?));
            }
            Targets::Queue(transfer, id) => {
                return transfer.enqueue(self, server, plan.source, operator, owner, &id);
            }
            Targets::Cancel(id) => {
                return Ok(if self.lock().db.cancel_queue(id)? {
                    Outcome::Cancelled(id)
                } else {
                    Outcome::Conflict
                });
            }
            Targets::Items(transfer) => {
                return transfer
                    .apply(self, server, plan.source, operator, owner)
                    .await;
            }
        };
        let worlds = unique_worlds(server);
        let mut skipped = Skipped::default();
        let ids = targets.iter().flat_map(|t| t.ids.iter().copied());
        let batch = self
            .lock()
            .db
            .begin(crate::now(), operator, owner, plan.source, ids)?;
        let mut results = Vec::new();
        let mut uncertain = 0;
        let mut written = Vec::new();
        for target in targets {
            let world = worlds.get(&target.loc.world);
            let desired = self.eligible(&target, plan.source, Some(batch), world, &mut skipped)?;
            if let (Some(world), Some((from, to))) = (world, desired) {
                match target
                    .stage_drops(self, server, world, plan.source, batch, from)
                    .await?
                {
                    WriteOutcome::Complete => {
                        target.set(self, world, to).await;
                        written.push((target, to));
                        continue;
                    }
                    WriteOutcome::Pending => {
                        uncertain += target.ids.len();
                        continue;
                    }
                    WriteOutcome::Conflict => skipped.conflict += target.ids.len(),
                }
            }
            results.extend(target.ids.into_iter().map(|id| (id, false)));
        }
        // A later write can invalidate an earlier one through neighbor updates.
        let final_worlds = unique_worlds(server);
        for (target, to) in written {
            let current = || match final_worlds.get(&target.loc.world) {
                Some(world) => {
                    target.current(self, world, plan.source, Some(batch), &target.to, to)
                }
                None => Ok(false),
            };
            if current()?
                && (plan.source.is_none()
                    || target.drops.slots.is_empty()
                    || (matches!(
                        target
                            .drops
                            .write(self, server, plan.source, batch, current)
                            .await?,
                        WriteOutcome::Complete
                    ) && current()?))
            {
                results.extend(target.ids.into_iter().map(|id| (id, true)));
            } else {
                uncertain += target.ids.len();
            }
        }
        self.lock().db.finish(batch, plan.source, &results)?;
        Ok(Outcome::Applied(
            batch,
            results.iter().filter(|(_, done)| *done).count(),
            skipped,
            uncertain,
        ))
    }
}
