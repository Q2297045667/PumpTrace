//! A filtered item transaction always includes its other endpoints.
mod chains;
mod checkpoint;
mod custody;
mod edit;
mod endpoint;
mod group;
mod prepare;
mod queue;
mod recover;
mod repair;
mod replay;

#[cfg(test)]
mod tests;

use crate::{
    Runtime,
    filter::Action,
    items::{self, Slots},
    storage::{Delta, Location, Store},
};
pub(crate) use checkpoint::load_evidence;
pub(crate) use custody::owner;
use endpoint::Endpoint;
pub(crate) use group::{Group, Request};
use std::collections::BTreeMap;

pub(crate) enum WriteOutcome {
    Complete,
    Conflict,
    Pending,
}

impl WriteOutcome {
    pub(crate) fn audit_status(&self) -> &'static str {
        match self {
            Self::Complete => "done",
            Self::Conflict => "conflict",
            Self::Pending => "uncertain",
        }
    }
}

#[derive(Default)]
pub struct Transfer {
    ids: Vec<i64>,
    ground: BTreeMap<String, Location>,
    pub slots: BTreeMap<(Store, usize), (Delta, Vec<i64>)>,
}

type Updates = BTreeMap<Store, Update>;

struct Update {
    live: Endpoint,
    before: Slots,
    cleared: Slots,
    after: Slots,
}

impl Runtime {
    pub(crate) fn store_busy(&self, store: &Store) -> bool {
        self.capture.contains_store(store) || self.tracker.in_use(store)
    }
}

impl Transfer {
    /// Validate one observed movement before combining it with any other row.
    pub fn linked(action: Action, deltas: &[Delta]) -> bool {
        if deltas.len() < 2 || items::changes_totals(deltas.iter()) {
            return false;
        }
        let mut outgoing = 0;
        let mut incoming = 0;
        for d in deltas {
            let old = d.before.as_ref().map_or(0, |s| s.count);
            let new = d.after.as_ref().map_or(0, |s| s.count);
            match &d.store {
                Store::Ground(_) => {
                    if d.slot != 0 || d.ground_xyz.is_none() || old == new {
                        return false;
                    }
                    if let (Some(from), Some(to)) = (&d.before, &d.after)
                        && !from.same_item(to)
                    {
                        return false;
                    }
                    if old > new {
                        outgoing += 1;
                    } else {
                        incoming += 1;
                    }
                    if matches!(action, Action::Drop | Action::Death) && old != 0
                        || action == Action::Merge && old == 0
                    {
                        return false;
                    }
                }
                Store::Player(_) if action == Action::Death && old > 0 && new == 0 => {}
                Store::Container(_, name)
                    if action == Action::Hopper && name == "minecraft:hopper" && new > old => {}
                _ if matches!(action, Action::Drop | Action::Pickup) => {}
                _ => return false,
            }
        }
        match action {
            Action::Death => incoming > 0 && outgoing == 0,
            Action::Drop => incoming == 1 && outgoing == 0,
            Action::Hopper | Action::Pickup => outgoing == 1 && incoming == 0,
            Action::Merge => outgoing == 1 && incoming == 1,
            _ => false,
        }
    }
}
