//! Match pre-mutation hints with actual slot changes and a specific item entity.

mod pickup;
mod spawn;

use super::coordinates;
use crate::{
    Trace,
    filter::Action,
    items::{self, Stack},
    player_id,
    storage::{Delta, Location, Store},
    world_key,
};
use pumpkin_plugin_api::{Player, World, uuid};

const MAX_CANDIDATES: usize = 32;
const PICKUP_SCAN: f64 = 3.0;

pub(super) struct Candidate {
    runtime: i32,
    id: String,
    xyz: [i32; 3],
    stack: Stack,
}

pub(super) enum Movement {
    Drop {
        world: String,
        origin: (f64, f64, f64),
        spawns: Vec<i32>,
        expected: Option<(String, u8)>,
    },
    Death {
        loc: Location,
        spawns: Vec<i32>,
        settling: bool,
    },
    Pickup {
        world: String,
        candidates: Vec<Candidate>,
    },
    Unresolved(Action),
}

fn matches(stack: &Stack, name: &str, count: u8) -> bool {
    stack.count == count
        && (stack.name == name || stack.name.strip_prefix("minecraft:") == Some(name))
}

impl Delta {
    pub(crate) fn ground(
        id: String,
        xyz: [i32; 3],
        before: Option<Stack>,
        after: Option<Stack>,
    ) -> Self {
        Self {
            store: Store::Ground(id),
            slot: 0,
            ground_xyz: Some(xyz),
            before,
            after,
        }
    }
}

impl Movement {
    pub(super) fn drop(p: &Player, expected: Option<(String, u8)>) -> Self {
        Self::Drop {
            world: world_key(&p.get_world()),
            origin: p.get_position(),
            spawns: vec![],
            expected,
        }
    }

    pub(super) fn action(&self) -> Action {
        match self {
            Self::Drop { .. } => Action::Drop,
            Self::Pickup { .. } => Action::Pickup,
            Self::Death { .. } => Action::Death,
            Self::Unresolved(action) => *action,
        }
    }

    pub(super) fn involves(&self, id: &str) -> bool {
        matches!(self, Self::Pickup { candidates, .. } if candidates.iter().any(|v|v.id==id))
    }

    pub(super) fn spawned(&self, runtime: i32) -> bool {
        matches!(self,Self::Drop{spawns,..}|Self::Death{spawns,..} if spawns.contains(&runtime))
    }

    pub(super) async fn resolve(
        self,
        live: &World,
        changes: &[Delta],
    ) -> Option<(Location, Vec<Delta>)> {
        let mut found = None;
        let mut consider = |xyz, ground: Delta| {
            if !items::changes_totals(changes.iter().chain([&ground])) {
                if found.is_some() {
                    return None;
                }
                found = Some((
                    Location {
                        world: world_key(live),
                        xyz,
                    },
                    vec![ground],
                ));
            }
            Some(())
        };
        match self {
            Self::Death { loc, spawns, .. } if loc.world == world_key(live) => {
                let mut ground = Vec::new();
                let mut missing = changes
                    .iter()
                    .map(|d| d.before.as_ref())
                    .collect::<Option<Vec<_>>>()?;
                for runtime in spawns {
                    let entity = live.get_entity_by_id(runtime)?;
                    let Some(item) = entity.get_item_stack() else {
                        continue;
                    };
                    let stack = Stack::read(&item).await.ok()?;
                    let index = missing.iter().position(|other| **other == stack)?;
                    missing.swap_remove(index);
                    let id = uuid::to_string(entity.get_uuid());
                    ground.push(Delta::ground(id, loc.xyz, None, Some(stack)));
                }
                // Vanishing equipment can leave an unmatched loss. Keep the observed
                // UUIDs for lookup. Transfer::linked refuses the unbalanced transaction.
                return (!ground.is_empty()).then_some((loc, ground));
            }
            Self::Drop {
                world,
                spawns,
                expected,
                ..
            } if world == world_key(live) => {
                for runtime in spawns {
                    let Some(entity) = live.get_entity_by_id(runtime) else {
                        continue;
                    };
                    let Some(item) = entity.get_item_stack() else {
                        continue;
                    };
                    let stack = Stack::read(&item).await.ok()?;
                    if expected
                        .as_ref()
                        .is_some_and(|(name, count)| !matches(&stack, name, *count))
                    {
                        continue;
                    }

                    let xyz = coordinates(entity.get_position());
                    let id = uuid::to_string(entity.get_uuid());
                    consider(xyz, Delta::ground(id, xyz, None, Some(stack)))?;
                }
            }
            Self::Pickup { world, candidates } if world == world_key(live) => {
                for Candidate { id, xyz, stack, .. } in candidates {
                    let after = match live.get_entity_by_uuid(uuid::parse(&id)?) {
                        Some(entity) => Some(Stack::read(&entity.get_item_stack()?).await.ok()?),
                        None => None,
                    };
                    if after.as_ref().is_some_and(|s| s.count >= stack.count) {
                        continue;
                    }
                    consider(xyz, Delta::ground(id, xyz, Some(stack), after))?;
                }
            }
            _ => return None,
        }
        found
    }
}

impl Trace {
    pub(super) fn mark_movement(&self, p: &Player, movement: Movement) {
        if let Some(w) = self.lock().tracker.players.get_mut(&player_id(p)) {
            w.dirty = true;
            w.movement = Some(if w.movement.is_some() {
                Movement::Unresolved(movement.action())
            } else {
                movement
            });
        }
    }
}
