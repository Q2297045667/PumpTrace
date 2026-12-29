use super::{
    Boundary,
    movement::Movement,
    snapshot::{differences, snapshot},
};
use crate::{Trace, items, player_id, storage::Store, warn};
use pumpkin_plugin_api::{Player, Server, uuid};

const SAMPLE_INTERVAL: i32 = 10;

impl Trace {
    pub(super) fn missed_items(&self, error: anyhow::Error) {
        let mut rt = self.lock();
        rt.capture.lost.inventory += 1;
        if rt.capture.lost.inventory.0.is_power_of_two() {
            warn(format!("missed inventory snapshot: {error:#}"));
        }
    }

    pub(super) async fn sample_player(&self, p: &Player, boundary: Boundary<'_>) {
        let id = player_id(p);
        let key = Store::Player(id.clone());
        let mut stores = {
            let rt = self.lock();
            let mut stores = Vec::new();
            if let Some(w) = rt.tracker.players.get(&id) {
                // A pickup and its later deposit form one reversible transaction.
                if w.dirty
                    && !matches!(boundary, Boundary::Flush)
                    && p.get_inventory().get_cursor_item().is_some()
                {
                    return;
                }
                stores.extend(
                    w.before
                        .keys()
                        .filter(|s| matches!(s, Store::Container(..)))
                        .cloned(),
                );
                if w.passive {
                    stores.extend_from_slice(&w.view);
                }
            }
            if let Boundary::Click(view) = boundary {
                stores.extend_from_slice(view);
            }
            stores.sort_unstable();
            stores.dedup();
            stores
        };
        // Keep replays out while NBT serialization or ground matching yields.
        // The watch's dirty flag alone cannot cover an ambient poll.
        stores.push(key.clone());
        stores.push(Store::Ender(id.clone()));
        let Some(_reading) = self.reserve_samples(&stores) else {
            return;
        };
        let current = snapshot(&p.get_world(), &stores, Some((p, &id))).await;
        let (deltas, movement) = {
            let mut rt = self.lock();
            let watch = rt.tracker.players.entry(id).or_default();
            watch.entity_id = p.as_entity().get_id();
            watch.phase = (p.get_id().low % SAMPLE_INTERVAL as u64) as i32;
            let mut current = match current {
                Ok(value) => value,
                Err(error) => {
                    // Never turn a missing endpoint into a one-sided transfer.
                    watch.before.clear();
                    watch.movement = None;
                    watch.dirty = false;
                    drop(rt);
                    self.missed_items(error);
                    return;
                }
            };
            if watch.passive
                && !matches!(boundary, Boundary::Flush)
                && current
                    .get(&key)
                    .and_then(|s| s.get(items::CURSOR))
                    .is_some_and(Option::is_some)
            {
                return;
            }
            // A command can kill a player between ticks. A poll may see the empty
            // inventory before Pumpkin has inserted all of the item entities.
            // Wait for one quiet tick, unless a pickup, merge or logout needs the
            // pre-transfer snapshot now.
            if matches!(boundary, Boundary::Poll)
                && let Some(Movement::Death { settling, .. }) = &mut watch.movement
                && std::mem::take(settling)
            {
                return;
            }
            let deltas = differences(std::mem::take(&mut watch.before), &current);
            watch.dirty = matches!(boundary, Boundary::Click(_));
            current.retain(|store, _| {
                !matches!(store, Store::Container(..))
                    || matches!(boundary, Boundary::Click(view) if view.contains(store))
                    || (watch.passive && watch.view.contains(store))
            });
            watch.before = current;
            (deltas, watch.movement.take())
        };
        match deltas {
            Ok(mut changes) if !changes.is_empty() => {
                let action = movement.as_ref().map(Movement::action);
                let mut ground = None;
                if let Some(movement) = movement
                    && let Some((loc, delta)) = movement.resolve(&p.get_world(), &changes).await
                {
                    ground = Some(loc);
                    changes.extend(delta);
                }
                self.lock().record_items(Some(p), changes, action, ground);
            }
            Ok(_) => {}
            Err(error) => self.missed_items(error),
        }
    }

    pub async fn sample_items(&self, server: &Server, tick: Option<i32>) {
        self.finish_automatic(server, None).await;
        self.lock().tracker.protected.retain(|_, delay| {
            *delay = delay.saturating_sub(1);
            *delay > 0
        });
        let retries = std::mem::take(&mut self.lock().tracker.check_login);
        for id in retries {
            if let Some(p) = uuid::parse(&id).and_then(|uuid| server.get_player_by_uuid(uuid))
                && let Err(error) = self.process_queue(server, &p).await
            {
                warn(format!("offline replay failed: {error:#}"));
            }
        }
        let Some(tick) = tick else {
            for p in server.get_all_players() {
                self.sample_player(&p, Boundary::Flush).await;
            }
            return;
        };
        // Spread ambient snapshots across ticks. Finish pending clicks immediately.
        let phase = tick.rem_euclid(SAMPLE_INTERVAL);
        let due = self
            .lock()
            .tracker
            .players
            .iter()
            .filter(|(_, w)| w.dirty || w.phase == phase)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in due {
            if let Some(p) = uuid::parse(&id).and_then(|uuid| server.get_player_by_uuid(uuid)) {
                self.sample_player(&p, Boundary::Poll).await;
            }
        }
    }
}
