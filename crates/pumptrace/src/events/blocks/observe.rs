use super::{Expected, Pending};
use crate::{
    Trace,
    events::{block_location, loaded, loot, namespaced},
    filter::Action,
    now, player_id,
    storage::State,
};
use pumpkin_plugin_api::{
    EventHandler, EventRef, Player, Server, World,
    common::BlockPos,
    events::{BlockBreakEvent, BlockPlaceEvent},
};

enum Observation<'a> {
    Place(&'a Player, &'a str),
    Break(Option<&'a Player>, &'a str, bool),
    Bucket(&'a Player, Action),
    Sign(&'a Player, String),
    Environment(Action, &'static str, Option<u16>),
}

impl Trace {
    pub(crate) fn observe_environment(
        &self,
        world: &World,
        at: BlockPos,
        action: Action,
        cause: &'static str,
        expected: Option<u16>,
    ) {
        self.observe(world, at, Observation::Environment(action, cause, expected));
    }

    pub(crate) fn destroy(&self, world: &World, at: BlockPos, block: &str, should_drop: bool) {
        self.observe(world, at, Observation::Break(None, block, should_drop));
    }

    pub(crate) fn bucket(&self, world: &World, at: BlockPos, player: &Player, action: Action) {
        self.observe(world, at, Observation::Bucket(player, action));
    }

    pub(crate) fn sign(&self, world: &World, at: BlockPos, player: &Player, text: String) {
        self.observe(world, at, Observation::Sign(player, text));
    }

    fn observe(&self, world: &World, at: BlockPos, event: Observation<'_>) {
        let loc = block_location(world, at);
        if !loaded(world, loc.xyz) {
            return;
        }
        let current = world.get_block_state(at);
        if current.is_air && matches!(event, Observation::Environment(Action::Explosion, ..)) {
            return;
        }
        let before = State::live(world, loc.xyz, &current, self.settings().config.log_signs);
        let mut runtime = self.lock();
        let capture = &mut runtime.capture;
        let mut drops = loot::Drops::None;
        if let Observation::Break(player, block, should_drop) = event {
            if current.is_air || before.name != namespaced(block) {
                return;
            }
            // A shape update, fluid, or blast can lead to a second notification
            // through break_block_if_state before the first change is committed.
            if player.is_none()
                && let Some(previous) = capture.pending.get_mut(&loc)
                && previous.before == before
                && matches!(previous.action, Action::Natural | Action::Explosion)
            {
                if should_drop {
                    previous.drops.expect_loot();
                }
                return;
            }
            if should_drop {
                drops.expect_loot();
            }
        }
        // The blast can invalidate nearby supports before it processes those same
        // blocks. Keep the original blast attribution until the first actual write.
        if let Some(previous) = capture.pending.get(&loc)
            && previous.before == before
            && previous.action == Action::Explosion
            && matches!(event, Observation::Environment(Action::Natural, ..))
        {
            return;
        }
        // Two edits may hit the same coordinate before tick end.
        if let Some(previous) = capture.pending.remove(&loc) {
            capture.complete(loc.clone(), previous, &current, before.clone());
        }
        let (action, player, uuid, expected) = match event {
            Observation::Place(player, block) => (
                Action::Place,
                player.get_name(),
                player_id(player),
                Expected::Placed(namespaced(block)),
            ),
            Observation::Break(Some(player), ..) => (
                Action::Break,
                player.get_name(),
                player_id(player),
                Expected::Removed,
            ),
            Observation::Break(None, ..) => (
                Action::Natural,
                "#destroy".into(),
                String::new(),
                Expected::Removed,
            ),
            Observation::Sign(p, text) => (
                Action::Sign,
                p.get_name(),
                player_id(p),
                Expected::Sign(text),
            ),
            Observation::Bucket(player, action) => (
                action,
                player.get_name(),
                player_id(player),
                Expected::Changed(None),
            ),
            Observation::Environment(action, cause, state) => {
                let expected = match cause {
                    "#decay" => Expected::Removed,
                    _ => Expected::Changed(state),
                };
                (action, cause.into(), String::new(), expected)
            }
        };
        let Some(order) = capture.reserve() else {
            return;
        };
        capture.pending.insert(
            loc,
            Pending {
                time: now(),
                order,
                player,
                uuid,
                action,
                expected,
                drops,
                wait_ticks: 0,
                verified: None,
                before,
            },
        );
    }
}

impl EventHandler<BlockPlaceEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, BlockPlaceEvent>) {
        if let Ok(e) = event.get()
            && !e.cancelled
        {
            self.observe(
                &e.player.get_world(),
                e.block_pos,
                Observation::Place(&e.player, &e.block_placed),
            );
        }
    }
}

impl EventHandler<BlockBreakEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, BlockBreakEvent>) {
        if let Ok(e) = event.get()
            && !e.cancelled
            && (e.player.is_some() || !self.lock().replaying_blocks)
        {
            self.observe(
                &e.target_world,
                e.block_pos,
                Observation::Break(e.player.as_ref(), &e.block, e.should_drop),
            );
        }
    }
}
