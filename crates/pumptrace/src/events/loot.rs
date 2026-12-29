//! Link a block's rolled loot to real entities before pickup, merge or suction.
mod settle;
mod spawn;

use crate::{
    items::Stack,
    storage::{Delta, Loot},
};

const MAX_DROPS: usize = 64;
// A busy host can process several catch-up ticks between the block write
// and its loot notification. Keep reservations bounded even for empty rolls.
const MAX_WAIT_TICKS: u8 = 10;

pub(super) struct Spawn {
    position: (f64, f64, f64),
    sequence: i64,
    ticks_left: u8,
}

impl Spawn {
    pub(super) fn wait(&mut self) -> bool {
        self.ticks_left -= 1;
        self.ticks_left > 0
    }
}

pub(super) enum Drops {
    None,
    Awaiting,
    Unresolved,
    Reading,
    Resolving,
    Watching {
        expected: Vec<Stack>,
        spawned: Vec<i32>,
    },
    Linked(Vec<Delta>),
}

impl Drops {
    pub(super) fn expect_loot(&mut self) {
        if matches!(self, Self::None) {
            *self = Self::Awaiting;
        }
    }

    pub(super) fn wait(&self, ticks: &mut u8) -> bool {
        if *ticks >= MAX_WAIT_TICKS
            || matches!(self, Self::None | Self::Linked(_) | Self::Unresolved)
        {
            return false;
        }
        *ticks += 1;
        true
    }

    fn claim(&mut self, runtime: i32, death: bool) -> bool {
        match self {
            Self::None => return false,
            Self::Watching { spawned, .. } if !death && spawned.len() < MAX_DROPS => {
                spawned.push(runtime)
            }
            _ => *self = Self::Unresolved,
        }
        true
    }

    pub(super) fn finish(self) -> Loot {
        match self {
            Self::None => Loot::None,
            Self::Linked(slots) => Loot::Linked(slots),
            _ => Loot::Unresolved,
        }
    }
}
