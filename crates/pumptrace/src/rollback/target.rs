use super::{Skipped, Target};
use crate::{
    Trace,
    events::{loaded, pos},
    storage::{State, Store},
    transfer::WriteOutcome,
};
use anyhow::Result;
use pumpkin_plugin_api::{
    Server, World,
    world::{self, BlockFlags},
};

impl Target {
    pub(crate) fn has_sign(&self) -> bool {
        self.from.sign.is_some() || self.to.sign.is_some()
    }

    pub(super) fn has_container(&self) -> bool {
        self.from.container.is_some() || self.to.container.is_some()
    }

    pub(super) fn current(
        &self,
        trace: &Trace,
        world: &World,
        source: Option<i64>,
        batch: Option<i64>,
        expected: &State,
        id: u16,
    ) -> Result<bool> {
        let rt = trace.lock();
        if rt.capture.failed
            || rt.capture.contains(&self.loc)
            || !rt.db.current(&self.loc, &self.ids, source, batch)?
        {
            return Ok(false);
        }
        for state in [&self.from, &self.to] {
            if state.container.is_some() {
                let store = Store::Container(self.loc.clone(), state.name.clone());
                if rt.store_busy(&store) || rt.db.pending_store(&store)? {
                    return Ok(false);
                }
            }
        }
        Ok(loaded(world, self.loc.xyz) && expected.matches_live(world, self.loc.xyz, id))
    }

    // Reclaim mined stacks before returning a block. On restore, only reserve
    // the right to spawn here: neighbor updates must settle before any credit.
    pub(super) async fn stage_drops(
        &self,
        trace: &Trace,
        server: &Server,
        world: &World,
        source: Option<i64>,
        batch: i64,
        from: u16,
    ) -> Result<WriteOutcome> {
        if self.drops.slots.is_empty() {
            return Ok(WriteOutcome::Complete);
        }
        let current = || self.current(trace, world, source, Some(batch), &self.from, from);
        if source.is_some() {
            return Ok(
                if self
                    .drops
                    .eligible(trace, server, source, Some(batch))
                    .await?
                    && current()?
                {
                    WriteOutcome::Complete
                } else {
                    WriteOutcome::Conflict
                },
            );
        }
        let outcome = self
            .drops
            .write(trace, server, source, batch, current)
            .await?;
        if matches!(outcome, WriteOutcome::Complete) && !current()? {
            return Ok(WriteOutcome::Pending);
        }
        Ok(outcome)
    }

    pub(super) async fn set(&self, trace: &Trace, world: &World, to: u16) {
        if self.from == self.to {
            return;
        }
        trace.lock().replaying_blocks = true;
        let at = pos(self.loc.xyz);
        if self.from.name != self.to.name || self.from.props != self.to.props {
            let flags = BlockFlags::NOTIFY_LISTENERS
                | BlockFlags::NOTIFY_NEIGHBORS
                | BlockFlags::SKIP_DROPS;
            world.set_block_state(at, to, flags).await;
        }
        if let Some(data) = &self.to.sign
            && world.get_block_state_id(at) == to
            && let Err(err) = world.set_block_entity_nbt(at, data)
        {
            crate::warn(format!("sign restore failed: {err}"));
        }
        trace.lock().replaying_blocks = false;
    }
}

impl State {
    /// Resolve names and properties again. The host may silently drop unrecognized properties.
    pub(super) fn safe_id(&self) -> Option<u16> {
        let id = world::resolve_block_state(&self.name, &self.props)?;
        let block = world::get_block_state_by_id(id)?;
        let expected = Self::snapshot(&block);
        if !self.valid_entity(&block)
            || self.props.iter().any(|(k, v)| {
                (k == "half" && matches!(v.as_str(), "upper" | "lower")) || k == "part"
            })
            || self.name != expected.name
            || self.props != expected.props
        {
            return None;
        }
        Some(id)
    }
}

impl Trace {
    pub(super) fn eligible(
        &self,
        target: &Target,
        source: Option<i64>,
        batch: Option<i64>,
        world: Option<&World>,
        skipped: &mut Skipped,
    ) -> Result<Option<(u16, u16)>> {
        let count = target.ids.len();
        let loc = &target.loc;
        let Some(world) = world.filter(|w| loaded(w, loc.xyz)) else {
            skipped.unloaded += count;
            return Ok(None);
        };
        let (Some(from), Some(to)) = (target.from.safe_id(), target.to.safe_id()) else {
            skipped.unsupported += count;
            return Ok(None);
        };
        if !target.current(self, world, source, batch, &target.from, from)? {
            skipped.conflict += count;
            return Ok(None);
        }
        Ok(Some((from, to)))
    }
}
