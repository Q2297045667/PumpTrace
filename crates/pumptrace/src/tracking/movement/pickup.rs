use super::{Candidate, MAX_CANDIDATES, Movement, PICKUP_SCAN, coordinates, matches};
use crate::{
    Trace, filter::Action, items::Stack, player_id, storage::Store, tracking::Boundary, world_key,
};
use pumpkin_plugin_api::{
    EventHandler, EventRef, Player, Server, events::EntityPickupItemEvent, uuid,
};

impl Movement {
    async fn pickup(p: &Player, name: &str, count: u8) -> Self {
        // The pickup event carries the collector's runtime ID, not the item's.
        let (x, y, z) = p.get_position();
        let world = p.get_world();
        let r = PICKUP_SCAN;
        let mut candidates = Vec::new();
        for entity in world.get_entities_in_box((x - r, y - r, z - r), (x + r, y + r, z + r)) {
            if entity.get_pickup_delay() != Some(0) {
                continue;
            }
            let Some(item) = entity.get_item_stack() else {
                continue;
            };
            let Ok(stack) = Stack::read(&item).await else {
                return Self::Unresolved(Action::Pickup);
            };
            if !matches(&stack, name, count) {
                continue;
            }
            if candidates.len() >= MAX_CANDIDATES {
                return Self::Unresolved(Action::Pickup);
            }
            candidates.push(Candidate {
                runtime: entity.get_id() as i32,
                id: uuid::to_string(entity.get_uuid()),
                xyz: coordinates(entity.get_position()),
                stack,
            });
        }
        Self::Pickup {
            world: world_key(&world),
            candidates,
        }
    }
}

impl EventHandler<EntityPickupItemEvent> for Trace {
    async fn handle(&self, server: Server, event: EventRef<'_, EntityPickupItemEvent>) {
        if let Ok(mut e) = event.get()
            && !e.cancelled
            && !self.allow_pickup(&server, &e).await
        {
            cancel!(event, e);
        }
    }
}

impl Trace {
    async fn allow_pickup(&self, server: &Server, e: &EntityPickupItemEvent) -> bool {
        let id = self
            .lock()
            .tracker
            .players
            .iter()
            .find_map(|(id, w)| (w.entity_id == e.entity_id as u32).then_some(id.clone()));
        let player = id
            .as_deref()
            .and_then(uuid::parse)
            .and_then(|id| server.get_player_by_uuid(id))
            .filter(|p| p.as_entity().get_id() == e.entity_id as u32);
        // An offline replay runs during login, before the first player snapshot exists.
        let player = player.or_else(|| {
            let rt = self.lock();
            if rt.tracker.replay.is_empty() && rt.tracker.held.is_empty() {
                return None;
            }
            drop(rt);
            server
                .get_all_players()
                .into_iter()
                .find(|p| p.as_entity().get_id() == e.entity_id as u32)
        });
        let ground_busy = || {
            self.lock()
                .tracker
                .replay
                .iter()
                .any(|s| matches!(s, Store::Ground(_)))
        };
        let Some(player) = player else {
            // The event can also describe a mob and does not identify the ground UUID.
            return !ground_busy();
        };
        // Reserve the collector before the first await. Another replay cannot start
        // between observing the slots and registering the pending pickup.
        let id = player_id(&player);
        let collector = [Store::Player(id.clone()), Store::Ender(id)];
        let Some(_collector) = self.reserve_samples(&collector) else {
            return false;
        };
        self.sample_player(&player, Boundary::Click(&[])).await;
        let movement = Movement::pickup(&player, &e.item_name, e.count).await;
        let stores = match &movement {
            Movement::Pickup { candidates, .. } => candidates
                .iter()
                .map(|v| Store::Ground(v.id.clone()))
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        if stores.is_empty() && ground_busy() {
            return false;
        }
        let Some(_ground) = self.reserve_samples(&stores) else {
            return false;
        };
        if let Movement::Pickup { candidates, .. } = &movement {
            self.finish_automatic(server, Some(&stores)).await;
            // A second collector can take the remainder before the first one's tick-end sample.
            let ids = candidates.iter().map(|c| c.runtime).collect::<Vec<_>>();
            self.flush_movements(server, &ids, &stores).await;
        }
        self.mark_movement(&player, movement);
        true
    }
}
