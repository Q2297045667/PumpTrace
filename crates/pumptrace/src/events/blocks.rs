//! Keep the pre-mutation candidate separate from the verified edit.
mod observe;
#[cfg(test)]
mod tests;

use super::{Capture, loaded, loot, namespaced, pos};
use crate::{
    filter::Action,
    storage::{Change, Edit, Location, State},
    unique_worlds,
};
use pumpkin_plugin_api::{BlockState, Server, world};

impl State {
    pub fn snapshot(block: &BlockState) -> Self {
        let mut props = block.properties.clone();
        props.sort_unstable();
        Self {
            name: namespaced(&block.block_name),
            props,
            sign: None,
            container: None,
        }
    }
}

enum Expected {
    Placed(String),
    Removed,
    Changed(Option<u16>),
    Sign(String),
}

pub(super) struct Pending {
    time: i64,
    pub(super) order: i64,
    player: String,
    uuid: String,
    pub(super) action: Action,
    expected: Expected,
    pub(super) drops: loot::Drops,
    wait_ticks: u8,
    before: State,
    verified: Option<Box<State>>,
}

impl Pending {
    fn matches(&self, current: &BlockState, after: &State) -> bool {
        if &self.before == after {
            return false;
        }
        match &self.expected {
            Expected::Sign(_) => {
                self.before.name == after.name && self.before.sign.is_some() && after.sign.is_some()
            }
            // A wall variant and its standing block share the placement item.
            Expected::Placed(name) => {
                after.name == *name
                    || (!current.is_air
                        && world::get_block_by_name(name)
                            .zip(world::get_block_by_id(current.block_id))
                            .is_some_and(|(expected, placed)| {
                                expected.item_id == placed.item_id
                                    && world::get_block_by_name("minecraft:air")
                                        .is_some_and(|air| expected.item_id != air.item_id)
                            }))
            }
            Expected::Removed => current.is_air || current.is_liquid,
            Expected::Changed(state) => state.is_none_or(|id| current.id == id),
        }
    }
}

impl Capture {
    fn complete(&mut self, loc: Location, p: Pending, current: &BlockState, after: State) {
        if p.matches(current, &after) {
            self.record_block(loc, p, after);
        }
    }

    fn unavailable(&mut self, loc: Location, mut p: Pending) {
        let Some(after) = p.verified.take() else {
            self.lost.unloaded += 1;
            return;
        };
        // The block was observed, but the chunk left before loot could be verified.
        // Keep the history searchable without allowing this change to be replayed.
        p.drops = loot::Drops::Unresolved;
        self.record_block(loc, p, *after);
    }

    fn record_block(&mut self, loc: Location, p: Pending, after: State) {
        let detail = match p.expected {
            Expected::Sign(text) => Some(text),
            _ => None,
        };
        // Block observations finish later and in hash-map order.
        self.needs_sort |= self.ready.last().is_some_and(|last| last.id > p.order);
        self.ready.push(Edit {
            id: p.order,
            time: p.time,
            player: p.player,
            uuid: p.uuid,
            loc,
            action: p.action,
            change: Change::Block {
                detail,
                loot: p.drops.finish(),
                before: p.before,
                after,
            },
            rolled_by: None,
        });
    }

    pub(super) fn verify_blocks(&mut self, server: &Server, shutdown: bool, log_signs: bool) {
        let worlds = unique_worlds(server);
        for (loc, mut p) in std::mem::take(&mut self.pending) {
            let waiting = !shutdown && p.drops.wait(&mut p.wait_ticks);
            // Loot may arrive several ticks after the mutation. Snapshot the
            // first matching state now in case the last player leaves meanwhile.
            if (!waiting || p.verified.is_none())
                && let Some(world) = worlds.get(&loc.world)
                && loaded(world, loc.xyz)
            {
                let current = world.get_block_state(pos(loc.xyz));
                let after = State::live(world, loc.xyz, &current, log_signs);
                if !waiting {
                    self.complete(loc, p, &current, after);
                    continue;
                }
                if p.matches(&current, &after) {
                    p.verified = Some(Box::new(after));
                }
            }
            if waiting {
                self.pending.insert(loc, p);
            } else {
                self.unavailable(loc, p);
            }
        }
    }
}
