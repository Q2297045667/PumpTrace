use super::{MAX_CANDIDATES, Movement, PICKUP_SCAN, coordinates};
use crate::{Trace, filter::Action, items, world_key};
use pumpkin_plugin_api::{EventHandler, EventRef, Server, events::EntitySpawnEvent, uuid};

impl EventHandler<EntitySpawnEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, EntitySpawnEvent>) {
        let Ok(e) = event.get() else { return };
        if e.cancelled {
            return;
        }
        // Player::drop_item calls spawn_entity directly. The entity is not yet in the world.
        let (x, y, z) = e.position;
        {
            let rt = &mut *self.lock();
            let xyz = coordinates(e.position);
            if rt
                .tracker
                .spawning
                .as_ref()
                .is_some_and(|loc| loc.xyz == xyz && loc.world == world_key(&e.target_world))
            {
                return;
            }
            let mut death_owners = rt.tracker.players.values_mut().filter(|w| {
                matches!(&w.movement, Some(Movement::Death { loc, .. }) if loc.xyz == xyz && loc.world == world_key(&e.target_world))
            });
            let death = death_owners.next();
            let block =
                rt.capture
                    .spawned_drop(&e.target_world, e.position, e.entity_id, death.is_some());
            if let Some(w) = death {
                let second = death_owners.next();
                if block || second.is_some() {
                    for owner in std::iter::once(w).chain(second).chain(death_owners) {
                        owner.movement = Some(Movement::Unresolved(Action::Death));
                    }
                } else if let Some(Movement::Death {
                    spawns, settling, ..
                }) = &mut w.movement
                {
                    *settling = true;
                    if spawns.len() >= items::CURSOR {
                        w.movement = Some(Movement::Unresolved(Action::Death));
                    } else {
                        spawns.push(e.entity_id);
                    }
                }
                return;
            }
            if block || rt.tracker.players.is_empty() {
                return;
            }
            let mut matched = false;
            for w in rt.tracker.players.values_mut() {
                if let Some(Movement::Drop {
                    origin: (px, py, pz),
                    world,
                    spawns,
                    ..
                }) = &mut w.movement
                    && x == *px
                    && z == *pz
                    && (y - *py).abs() < PICKUP_SCAN
                    && *world == world_key(&e.target_world)
                {
                    matched = true;
                    if spawns.len() >= MAX_CANDIDATES {
                        w.movement = Some(Movement::Unresolved(Action::Drop));
                    } else {
                        spawns.push(e.entity_id);
                    }
                }
            }
            if matched {
                return;
            }
        }
        // Bundle use, Bedrock and some screen actions skip PlayerDropItemEvent.
        // Match Player::create_dropped_item's origin without touching the locked cursor.
        const EYE_OFFSET: f64 = 0.3;
        let possible = e.target_world.get_entities_in_box(
            (x - 0.01, y - PICKUP_SCAN, z - 0.01),
            (x + 0.01, y + PICKUP_SCAN, z + 0.01),
        );
        for actor in possible {
            let origin = actor.get_position();
            if x != origin.0
                || z != origin.2
                || (origin.1 + (f64::from(actor.get_eye_height()) - EYE_OFFSET) - y).abs() > 1.0e-6
            {
                continue;
            }
            let id = uuid::to_string(actor.get_uuid());
            let mut rt = self.lock();
            if let Some(w) = rt.tracker.players.get_mut(&id) {
                w.dirty = true;
                w.movement = Some(if w.movement.is_some() {
                    Movement::Unresolved(Action::Drop)
                } else {
                    Movement::Drop {
                        world: world_key(&e.target_world),
                        origin,
                        spawns: vec![e.entity_id],
                        expected: None,
                    }
                });
            }
        }
    }
}
