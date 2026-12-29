use super::{Drops, MAX_DROPS, MAX_WAIT_TICKS, Spawn};
use crate::{
    Trace,
    events::{Capture, QUEUE_LIMIT, block_location},
    filter::Action,
    items::Stack,
    tracking::location_at,
};
use pumpkin_plugin_api::{
    EventHandler, EventRef, Server, World,
    events::{BlockDropItemEvent, ItemSpawnEvent},
};

impl EventHandler<ItemSpawnEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, ItemSpawnEvent>) {
        let Ok(e) = event.get() else { return };
        if e.cancelled {
            return;
        }
        let capture = &mut self.lock().capture;
        if !capture.pending.is_empty() && capture.item_spawns.len() < QUEUE_LIMIT {
            capture.item_spawns.insert(
                e.entity_id,
                Spawn {
                    position: e.position,
                    sequence: capture.sequence,
                    ticks_left: MAX_WAIT_TICKS,
                },
            );
        }
    }
}

impl Capture {
    // Manual throws skip ItemSpawnEvent. Death uses the same drop_stack
    // path as mining, so never give competing events the same entity.
    pub(crate) fn spawned_drop(
        &mut self,
        world: &World,
        position: (f64, f64, f64),
        runtime: i32,
        death: bool,
    ) -> bool {
        let Some(spawn) = self.item_spawns.remove(&runtime) else {
            return false;
        };
        if spawn.position != position {
            return false;
        }
        let loc = location_at(world, position);
        self.pending
            .get_mut(&loc)
            .is_some_and(|p| p.order <= spawn.sequence && p.drops.claim(runtime, death))
    }
}

impl EventHandler<BlockDropItemEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, BlockDropItemEvent>) {
        let e = match event.get() {
            Ok(e) => e,
            Err(err) => {
                crate::warn(err);
                for p in self.lock().capture.pending.values_mut() {
                    if matches!(
                        p.action,
                        Action::Break | Action::Explosion | Action::Natural
                    ) {
                        p.drops = Drops::Unresolved;
                    }
                }
                return;
            }
        };
        // Pumpkin passes no player here, even for a player mining the block.
        let loc = block_location(&e.target_world, e.block_pos);
        let order = {
            let mut rt = self.lock();
            let Some(p) = rt.capture.pending.get_mut(&loc) else {
                return;
            };
            if !matches!(
                p.action,
                Action::Break | Action::Explosion | Action::Natural
            ) {
                return;
            }
            if !matches!(p.drops, Drops::None | Drops::Awaiting) || e.items.len() > MAX_DROPS {
                p.drops = Drops::Unresolved;
                return;
            }
            if e.cancelled || e.items.is_empty() {
                p.drops = Drops::None;
                return;
            }
            p.drops = Drops::Reading;
            p.order
        };
        let mut expected = Vec::with_capacity(e.items.len());
        for item in e.items {
            let Ok(stack) = Stack::read(&item).await else {
                return;
            };
            expected.push(stack);
        }
        if let Some(p) = self.lock().capture.pending.get_mut(&loc)
            && p.order == order
            && matches!(p.drops, Drops::Reading)
        {
            p.drops = Drops::Watching {
                expected,
                spawned: vec![],
            };
        }
    }
}
