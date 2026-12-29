//! Capture stack handles synchronously and validate components before inventory writes.
mod changes;
mod components;
mod containers;
mod stack;
mod write;

use crate::storage::Store;
use anyhow::Result;
use components::Tag;
use pumpkin_plugin_api::{ItemStack, Player};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) use changes::{changes_totals, missing_destination, same_totals, take_deltas};
pub(crate) use containers::{container, container_busy, containers, count_container, prop};
pub(crate) use write::{check_slot, validate, write_container, write_ender, write_player};

// Pumpkin indices 0..36 storage, 36..40 boots through helmet, 40 off-hand.
pub const CURSOR: usize = 41;

pub type Slots = Vec<Option<Stack>>;

pub struct Captured(Vec<Option<ItemStack>>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    pub name: String,
    pub count: u8,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    components: BTreeMap<String, Tag>,
}

pub(crate) fn store(ender: bool, id: &str) -> Store {
    if ender {
        Store::Ender(id.into())
    } else {
        Store::Player(id.into())
    }
}

pub(crate) fn valid_player_slots(before: &Slots, after: &Slots) -> bool {
    before.len() == CURSOR + 1
        && after.len() == before.len()
        && before[CURSOR].is_none()
        && after[CURSOR].is_none()
}

impl Captured {
    pub async fn encode(self) -> Result<Slots> {
        let mut slots = Vec::with_capacity(self.0.len());
        for item in self.0 {
            slots.push(match item {
                Some(item) => Some(Stack::read(&item).await?),
                None => None,
            });
        }
        Ok(slots)
    }
}

pub(crate) fn player(p: &Player) -> Captured {
    let inv = p.get_inventory();
    let mut slots = inv.get_storage_contents();
    slots.extend(inv.get_armor_contents());
    slots.push(inv.get_off_hand());
    slots.push(inv.get_cursor_item());
    Captured(slots)
}

pub(crate) fn dead(p: &Player) -> bool {
    p.get_health() <= 0.0 || p.as_entity().is_dead()
}

pub(crate) fn busy(p: &Player) -> bool {
    dead(p) || p.has_open_inventory() || p.get_inventory().get_cursor_item().is_some()
}

pub(crate) fn ender(p: &Player) -> Captured {
    Captured(p.get_ender_chest().get_all_items())
}

pub(crate) fn personal(ender_chest: bool, p: &Player) -> Captured {
    if ender_chest { ender(p) } else { player(p) }
}
