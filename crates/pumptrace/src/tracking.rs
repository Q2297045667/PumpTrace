//! Resolve inventory events against the live stores after Pumpkin has processed the click.

// Pumpkin gives each event its own concrete record type with a cancelled field.
macro_rules! cancel {
    ($event:ident, $data:ident) => {
        $data.cancelled = true;
        if let Err(err) = $event.set($data) {
            crate::warn(err);
        }
    };
}
mod automatic;
mod containers;
mod guard;
mod inventory;
mod movement;
mod sample;
mod snapshot;

use crate::{
    Trace,
    items::Slots,
    storage::{Delta, Location, Store},
    world_key,
};
use automatic::Automatic;
pub(crate) use containers::container;
use movement::Movement;
use pumpkin_plugin_api::{
    Context, EventPriority, Player, World,
    events::{
        EntityPickupItemEvent, EntitySpawnEvent, InventoryClickEvent, InventoryCloseEvent,
        InventoryMoveItemEvent, InventoryOpenEvent, InventoryPickupItemEvent, ItemMergeEvent,
        PlayerDeathEvent, PlayerDropItemEvent, PlayerJoinEvent, PlayerSwapHandsEvent,
    },
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) fn coordinates((x, y, z): (f64, f64, f64)) -> [i32; 3] {
    [x.floor() as i32, y.floor() as i32, z.floor() as i32]
}

pub(crate) fn location_at(world: &World, pos: (f64, f64, f64)) -> Location {
    Location {
        world: world_key(world),
        xyz: coordinates(pos),
    }
}

pub(crate) fn location(player: &Player) -> Location {
    location_at(&player.get_world(), player.get_position())
}

type Snapshot = BTreeMap<Store, Slots>;

#[derive(Default)]
struct Watch {
    before: Snapshot,
    view: Vec<Store>,
    dirty: bool,
    entity_id: u32,
    movement: Option<Movement>,
    phase: i32,
    // Bedrock can change window slots without emitting a click.
    passive: bool,
}

enum Boundary<'a> {
    Poll,
    Flush,
    Click(&'a [Store]),
}

#[derive(Default)]
pub struct Tracker {
    players: HashMap<String, Watch>,
    automatic: Vec<Automatic>,
    sampling: HashMap<Store, usize>,
    protected: HashMap<String, u8>,
    pub replay: HashSet<Store>,
    pub spawning: Option<Location>,
    pub check_login: HashSet<String>,
    pub(crate) held: HashSet<String>,
}

impl Tracker {
    pub(crate) fn replaying(&self, id: &str, view: &[Store]) -> bool {
        self.held.contains(id)
            || self.replay.iter().any(|store| match store {
                Store::Player(owner) | Store::Ender(owner) => owner == id,
                Store::Container(..) => view.contains(store),
                Store::Ground(_) => false,
            })
    }

    pub fn in_use(&self, store: &Store) -> bool {
        if matches!(store, Store::Player(id) | Store::Ender(id) if self.held.contains(id))
            || self.sampling.contains_key(store)
            || self
                .automatic
                .iter()
                .any(|flow| flow.before.contains_key(store))
        {
            return true;
        }
        match store {
            Store::Player(id) | Store::Ender(id) => self.players.get(id).is_some_and(|p| p.dirty),
            Store::Ground(id) => self
                .players
                .values()
                .any(|p| p.movement.as_ref().is_some_and(|m| m.involves(id))),
            Store::Container(..) => self
                .players
                .values()
                .any(|p| p.view.contains(store) || p.before.contains_key(store)),
        }
    }

    // A live slot can change before the next ambient poll. Rebasing that
    // slot now would erase the intervening grant or movement from history.
    pub(crate) fn unsampled(&self, delta: &Delta) -> bool {
        let (Store::Player(id) | Store::Ender(id)) = &delta.store else {
            return false;
        };
        self.players
            .get(id)
            .and_then(|watch| watch.before.get(&delta.store))
            .is_some_and(|slots| slots.get(delta.slot) != Some(&delta.before))
    }

    pub fn rebase(&mut self, store: &Store, before: &Slots, after: Option<Slots>) {
        if let Store::Player(id) | Store::Ender(id) = store
            && let Some(watch) = self.players.get_mut(id)
        {
            if let Some(after) = after {
                // Keep other unsampled, unrelated changes visible on the next poll.
                if let Some(saved) = watch.before.get_mut(store) {
                    for ((slot, old), new) in saved.iter_mut().zip(before).zip(after) {
                        if old != &new {
                            *slot = new;
                        }
                    }
                } else {
                    watch.before.insert(store.clone(), after);
                }
            } else {
                watch.before.remove(store);
            }
        }
    }
}

impl Trace {
    pub fn register_tracking(&self, ctx: &Context) {
        self.listen::<PlayerDropItemEvent>(ctx, EventPriority::Highest, true);
        self.listen::<PlayerSwapHandsEvent>(ctx, EventPriority::Highest, true);
        self.listen::<EntitySpawnEvent>(ctx, EventPriority::Highest, false);
        self.listen::<EntityPickupItemEvent>(ctx, EventPriority::Highest, true);
        self.listen::<PlayerDeathEvent>(ctx, EventPriority::Highest, false);
        self.listen::<ItemMergeEvent>(ctx, EventPriority::Highest, true);
        self.listen::<InventoryPickupItemEvent>(ctx, EventPriority::Highest, true);
        self.listen::<PlayerJoinEvent>(ctx, EventPriority::Highest, false);
        self.listen::<InventoryOpenEvent>(ctx, EventPriority::Highest, true);
        self.listen::<InventoryClickEvent>(ctx, EventPriority::Highest, true);
        self.listen::<InventoryCloseEvent>(ctx, EventPriority::Highest, false);
        self.listen::<InventoryMoveItemEvent>(ctx, EventPriority::Highest, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context as _, Result};

    #[test]
    fn a_grant_between_polls_cannot_be_rebased_away() -> Result<()> {
        let mut tracker = Tracker::default();
        let store = Store::Player("Alex".into());
        let watch = tracker.players.entry("Alex".into()).or_default();
        watch.before.insert(store.clone(), vec![None, None]);
        let live: Slots = serde_json::from_str(r#"[{"name":"minecraft:diamond","count":7},null]"#)?;
        let mut delta = Delta {
            store: store.clone(),
            slot: 0,
            before: live[0].clone(),
            after: None,
            ground_xyz: None,
        };
        assert!(tracker.unsampled(&delta));
        let watch = tracker.players.get_mut("Alex").context("missing watch")?;
        watch.before.insert(store.clone(), live.clone());
        assert!(!tracker.unsampled(&delta));
        tracker.rebase(&store, &live, Some(vec![None, None]));
        assert!(tracker.unsampled(&delta));
        delta.after = delta.before.take();
        assert!(!tracker.unsampled(&delta));
        Ok(())
    }
}
