//! The host fires before a merge or hopper transfer and supplies no post-event.
//! Close overlapping snapshots before the next operation, and the rest at tick end.

use super::{
    Boundary, Snapshot,
    containers::physical,
    coordinates,
    snapshot::{differences, snapshot},
};
use crate::{
    Trace,
    events::QUEUE_LIMIT,
    filter::Action,
    items::Stack,
    storage::{Location, Store},
    unique_worlds, world_key,
};
use anyhow::{Context as _, Result, ensure};
use pumpkin_plugin_api::{
    EventHandler, EventRef, Server, World,
    events::{InventoryMoveItemEvent, InventoryPickupItemEvent, ItemMergeEvent},
    uuid,
};
use std::collections::BTreeMap;

pub(super) struct Automatic {
    pub(super) before: Snapshot,
    origin: Location,
    ground: BTreeMap<Store, [i32; 3]>,
    action: Action,
}

fn find_item(server: &Server, id: i32) -> Option<(World, Store)> {
    // Neither event contains a world. Do not use the same coordinates in a
    // different dimension, even if it also happens to contain a hopper.
    let mut found = None;
    for world in server.get_all_worlds() {
        if let Some(entity) = world.get_entity_by_id(id) {
            if found.is_some() || !entity.is_valid() || entity.get_pickup_delay().is_none() {
                return None;
            }
            found = Some((world, Store::Ground(uuid::to_string(entity.get_uuid()))));
        }
    }
    found
}

async fn observe(
    world: &World,
    stores: &[Store],
    before: bool,
) -> Result<(Snapshot, BTreeMap<Store, [i32; 3]>)> {
    let mut slots = snapshot(world, stores, None).await?;
    let mut positions = BTreeMap::new();
    for store in stores {
        if let Store::Ground(id) = store {
            let entity = world
                .get_entity_by_uuid(uuid::parse(id).context("invalid ground UUID")?)
                .filter(|e| e.is_valid());
            let item = if let Some(entity) = entity {
                if before {
                    positions.insert(store.clone(), coordinates(entity.get_position()));
                }
                let handle = entity.get_item_stack().context("missing item stack")?;
                Some(Stack::read(&handle).await?)
            } else {
                ensure!(!before, "missing ground entity");
                None
            };
            slots.insert(store.clone(), vec![item]);
        }
    }
    Ok((slots, positions))
}

impl Trace {
    pub(super) async fn flush_movements(&self, server: &Server, ids: &[i32], stores: &[Store]) {
        self.settle_drops(server, Some(ids)).await;
        let watchers = self
            .lock()
            .tracker
            .players
            .iter()
            .filter_map(|(id, w)| {
                let m = w.movement.as_ref()?;
                if ids.iter().any(|i| m.spawned(*i))
                    || stores
                        .iter()
                        .any(|s| matches!(s,Store::Ground(uid) if m.involves(uid)))
                {
                    uuid::parse(id)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        for id in watchers {
            if let Some(p) = server.get_player_by_uuid(id) {
                self.sample_player(&p, Boundary::Flush).await;
            }
        }
    }

    async fn begin_automatic(&self, world: &World, action: Action, stores: &[Store]) {
        if self.lock().tracker.automatic.len() >= QUEUE_LIMIT {
            self.missed_items(anyhow::anyhow!("automatic transfer queue full"));
            return;
        }
        let (before, ground) = match observe(world, stores, true).await {
            Ok(result) => result,
            Err(error) => {
                self.missed_items(error);
                return;
            }
        };
        let Some(first) = stores.first() else { return };
        let origin = match first {
            Store::Container(loc, _) => loc.clone(),
            Store::Ground(_) => Location {
                world: world_key(world),
                xyz: ground[first],
            },
            _ => return,
        };
        self.lock().tracker.automatic.push(Automatic {
            before,
            origin,
            ground,
            action,
        });
    }

    pub(super) async fn finish_automatic(&self, server: &Server, overlap: Option<&[Store]>) {
        let reserved;
        let (pending, _reading) = {
            let mut rt = self.lock();
            let pending = rt
                .tracker
                .automatic
                .extract_if(.., |flow| {
                    overlap.is_none_or(|stores| stores.iter().any(|s| flow.before.contains_key(s)))
                })
                .collect::<Vec<_>>();
            if pending.is_empty() {
                return;
            }
            reserved = pending
                .iter()
                .flat_map(|flow| flow.before.keys().cloned())
                .collect::<Vec<_>>();
            (pending, rt.tracker.reserve_for(self, &reserved))
        };
        let worlds = unique_worlds(server);
        for Automatic {
            before,
            origin,
            ground,
            action,
        } in pending
        {
            let Some(world) = worlds.get(&origin.world) else {
                self.missed_items(anyhow::anyhow!("ambiguous transfer world"));
                continue;
            };
            let stores = before.keys().cloned().collect::<Vec<_>>();
            match observe(world, &stores, false)
                .await
                .and_then(|(after, _)| differences(before, &after))
            {
                Ok(mut changes) => {
                    for d in &mut changes {
                        d.ground_xyz = ground.get(&d.store).copied();
                    }
                    self.lock()
                        .record_items(None, changes, Some(action), Some(origin));
                }
                Err(error) => self.missed_items(error),
            }
        }
    }
}

impl EventHandler<ItemMergeEvent> for Trace {
    async fn handle(&self, server: Server, event: EventRef<'_, ItemMergeEvent>) {
        let Ok(mut e) = event.get() else { return };
        if e.cancelled || e.entity_id == e.target_id {
            return;
        }
        let Some((world, primary)) = find_item(&server, e.entity_id) else {
            return;
        };
        let Some(other) = world.get_entity_by_id(e.target_id) else {
            return;
        };
        if !other.is_valid() || other.get_pickup_delay().is_none() {
            return;
        }
        let stores = [primary, Store::Ground(uuid::to_string(other.get_uuid()))];
        if stores[0] == stores[1] {
            return;
        }
        let Some(_reading) = self.reserve_samples(&stores) else {
            cancel!(event, e);
            return;
        };
        self.finish_automatic(&server, Some(&stores)).await;
        self.flush_movements(&server, &[e.entity_id, e.target_id], &stores)
            .await;
        self.begin_automatic(&world, Action::Merge, &stores).await;
    }
}

impl EventHandler<InventoryPickupItemEvent> for Trace {
    async fn handle(&self, server: Server, event: EventRef<'_, InventoryPickupItemEvent>) {
        let Ok(mut e) = event.get() else { return };
        if e.cancelled {
            return;
        }
        let Some((world, item)) = find_item(&server, e.item_entity_id) else {
            return;
        };
        let mut stores = physical(&world, e.block_pos);
        if !matches!(stores.as_slice(),[Store::Container(_,name)] if name=="minecraft:hopper") {
            return;
        }
        stores.push(item);
        let Some(_reading) = self.reserve_samples(&stores) else {
            cancel!(event, e);
            return;
        };
        self.finish_viewers(&server, &stores, "").await;
        self.flush_movements(&server, &[e.item_entity_id], &stores)
            .await;
        self.begin_automatic(&world, Action::Hopper, &stores).await;
    }
}

impl EventHandler<InventoryMoveItemEvent> for Trace {
    async fn handle(&self, server: Server, event: EventRef<'_, InventoryMoveItemEvent>) {
        if let Ok(mut e) = event.get()
            && !e.cancelled
        {
            let mut stores = physical(&e.target_world, e.source_pos);
            let target = physical(&e.target_world, e.target_pos);
            let complete = !stores.is_empty() && !target.is_empty();
            stores.extend(target);
            let Some(_reading) = self.reserve_samples(&stores) else {
                cancel!(event, e);
                return;
            };
            if !complete {
                return;
            }
            self.finish_viewers(&server, &stores, "").await;
            self.begin_automatic(&e.target_world, Action::Container, &stores)
                .await;
        }
    }
}
