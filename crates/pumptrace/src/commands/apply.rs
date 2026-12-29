use super::{Session, permission};
use crate::{
    now,
    rollback::{Applying, Outcome, Plan, Targets},
};
use anyhow::Result;

impl Session<'_> {
    pub(super) async fn confirm(&self, token: &str) -> Result<i32> {
        let trace = self.trace;
        let valid = |plan: &&Plan| plan.token == token && plan.expires > now();
        let source = trace
            .lock()
            .plans
            .get(&self.owner)
            .filter(valid)
            .map(|p| {
                let signs = matches!(&p.targets, Targets::Blocks(blocks) if blocks.iter().any(|t| t.has_sign()));
                (p.source, matches!(p.targets, Targets::Purge(_)), signs)
            });
        let Some((source, purge, signs)) = source else {
            return Ok(self.fail("expired"));
        };
        let action = if purge {
            "purge"
        } else if source.is_some() {
            "restore"
        } else {
            "rollback"
        };
        if !self.sender.has_permission(permission(action)).await
            || (signs && !self.sender.has_permission(permission("sensitive")).await)
        {
            return Ok(self.fail("denied"));
        }
        let plan = {
            let mut rt = trace.lock();
            if rt.applying || rt.capture.failed {
                drop(rt);
                return Ok(self.fail("busy"));
            }
            if rt.plans.get(&self.owner).filter(valid).is_none_or(|p| {
                p.source != source || matches!(p.targets, Targets::Purge(_)) != purge
            }) {
                None
            } else {
                rt.applying = true;
                rt.plans.remove(&self.owner)
            }
        };
        let Some(plan) = plan else {
            return Ok(self.fail("expired"));
        };
        let _guard = Applying(trace);
        plan.display(self.player.as_ref(), true);
        let name = self
            .player
            .as_ref()
            .map(|p| p.get_name())
            .unwrap_or_else(|| "console".into());
        let (batch, done, skipped, pending) =
            match trace.apply(self.server, plan, &name, &self.owner).await? {
                Outcome::Purged(0) => return Ok(self.fail("purge.changed")),
                Outcome::Purged(count) => {
                    self.send("purge.applied", &[("count", count.to_string())]);
                    return Ok(1);
                }
                Outcome::Queued(batch) => {
                    self.send("queue.add", &[("batch", batch.to_string())]);
                    return Ok(1);
                }
                Outcome::Cancelled(batch) => {
                    self.send("queue.cancelled", &[("batch", batch.to_string())]);
                    return Ok(1);
                }
                Outcome::Conflict => return Ok(self.fail("items.conflict")),
                Outcome::Applied(batch, done, skipped, pending) => (batch, done, skipped, pending),
            };
        self.send(
            "applied",
            &[
                ("batch", batch.to_string()),
                ("count", done.to_string()),
                ("pending", pending.to_string()),
            ],
        );
        self.skips(&skipped);
        if source.is_none() && done > 0 {
            self.send("undo", &[("batch", batch.to_string())]);
        }
        Ok(i32::from(done > 0 && pending == 0))
    }

    pub(super) fn cancel(&self) -> i32 {
        let console = self.sender.is_console();
        {
            let mut rt = self.trace.lock();
            rt.clearing.remove(&self.owner);
            if console {
                rt.repair = None;
            }
        }
        self.send("cancel", &[]);
        1
    }
}
