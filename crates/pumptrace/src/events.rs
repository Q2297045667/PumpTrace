//! Route world events and maintain the shared, ordered history queue.
pub(crate) mod audit;
mod backlog;
mod blocks;
mod environment;
mod inspect;
mod lifecycle;
mod loot;
pub(crate) mod piston;

use crate::{
    storage::{Change, Edit, Location, Store},
    warn, world_key,
};
use blocks::Pending;
pub(crate) use inspect::consume_interaction;
use pumpkin_plugin_api::{World, common::BlockPos};
use std::{collections::HashMap, num::Saturating};

pub(crate) const QUEUE_LIMIT: usize = 4096;

pub fn pos([x, y, z]: [i32; 3]) -> BlockPos {
    BlockPos { x, y, z }
}

pub fn loaded(world: &World, [x, y, z]: [i32; 3]) -> bool {
    (world.get_min_y()..world.get_max_y()).contains(&y) && world.is_chunk_loaded(x >> 4, z >> 4)
}

fn namespaced(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

fn block_location(world: &World, at: BlockPos) -> Location {
    Location {
        world: world_key(world),
        xyz: [at.x, at.y, at.z],
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct WriteStats {
    pub batches: u64,
    pub failures: u64,
    pub peak: usize,
    pub slowest: std::time::Duration,
}

/// These counters describe missed observations. Retriable writes have their own stats.
#[derive(Clone, Copy, Default)]
pub(crate) struct Losses {
    pub(crate) full_queue: Saturating<usize>,
    pub(crate) unloaded: Saturating<usize>,
    pub(crate) inventory: Saturating<usize>,
    pub(crate) explosion_limit: Saturating<usize>,
    pub(crate) piston_limit: Saturating<usize>,
}

impl Losses {
    pub(crate) fn total(self) -> usize {
        (self.full_queue
            + self.unloaded
            + self.inventory
            + self.explosion_limit
            + self.piston_limit)
            .0
    }
}

#[derive(Default)]
pub struct Capture {
    pending: HashMap<Location, Pending>,
    item_spawns: HashMap<i32, loot::Spawn>,
    ready: Vec<Edit>,
    needs_sort: bool,
    retry: Option<(String, usize)>,
    disk: backlog::Backlog,
    retry_ticks: u8,
    sequence: i64,
    pub(crate) lost: Losses,
    pub(crate) writes: WriteStats,
    pub failed: bool,
    task: Option<u32>,
}

impl Capture {
    pub(crate) fn backlog(&self) -> (usize, usize) {
        (self.ready.len() + self.disk.count, self.pending.len())
    }

    pub(crate) fn on_disk(&self) -> usize {
        self.disk.count
    }

    pub fn contains(&self, loc: &Location) -> bool {
        self.pending.contains_key(loc)
            || self
                .ready
                .iter()
                .any(|e| matches!(e.change, Change::Block { .. }) && &e.loc == loc)
    }

    pub(crate) fn contains_store(&self, store: &Store) -> bool {
        matches!(store, Store::Container(loc, _) if self.contains(loc))
            || self.ready.iter().any(|e| {
                matches!(&e.change, Change::Items(deltas) | Change::Block { loot: crate::storage::Loot::Linked(deltas), .. } if deltas.iter().any(|d| &d.store == store))
            })
    }

    fn reserve(&mut self) -> Option<i64> {
        if self.pending.len() + self.ready.len() >= QUEUE_LIMIT && !self.ready.is_empty() {
            self.failed = true;
            // Free one batch here. Syncing the entire queue would stall the event.
            if let Err(error) = self.spill_batch()
                && self.lost.full_queue.0 == 0
            {
                warn(format!("cannot spill history queue: {error:#}"));
            }
        }
        if self.pending.len() + self.ready.len() >= QUEUE_LIMIT {
            self.lost.full_queue += 1;
            if self.lost.full_queue.0 == 1 {
                warn("history queue full, losing edits");
            }
            return None;
        }
        self.writes.peak = self
            .writes
            .peak
            .max(self.ready.len() + self.pending.len() + self.disk.count + 1);
        self.sequence += 1;
        Some(self.sequence)
    }

    pub(crate) fn enqueue(&mut self, mut edit: Edit) {
        if let Some(order) = self.reserve() {
            edit.id = order;
            self.ready.push(edit);
        }
    }
}
