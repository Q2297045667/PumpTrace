use super::{Slots, Stack};
use crate::storage::{Delta, Store};
use std::collections::BTreeMap;

/// Take changed slots from the old snapshot, leaving their positions empty.
pub(crate) fn take_deltas<'a>(
    store: &'a Store,
    before: &'a mut Slots,
    after: &'a Slots,
) -> impl Iterator<Item = Delta> + 'a {
    before
        .iter_mut()
        .zip(after)
        .enumerate()
        .filter(|(_, (old, new))| old.as_ref() != new.as_ref())
        .map(move |(slot, (old, new))| Delta {
            store: store.clone(),
            slot,
            before: old.take(),
            after: new.clone(),
            ground_xyz: None,
        })
}

fn net_counts<'a>(
    changes: impl Iterator<Item = (&'a Option<Stack>, &'a Option<Stack>)>,
) -> impl Iterator<Item = i32> {
    let mut amounts = BTreeMap::new();
    for (old, new) in changes {
        for (sign, stack) in [(-1, old), (1, new)] {
            if let Some(s) = stack {
                *amounts.entry((&s.name, &s.components)).or_insert(0) += sign * i32::from(s.count);
            }
        }
    }
    amounts.into_values()
}

pub(crate) fn same_totals(before: &Slots, after: &Slots) -> bool {
    let changes = before.iter().zip(after).filter(|(old, new)| old != new);
    before.len() == after.len() && net_counts(changes).all(|amount| amount == 0)
}

pub fn changes_totals<'a>(changes: impl Iterator<Item = &'a Delta>) -> bool {
    net_counts(changes.map(|d| (&d.before, &d.after))).any(|amount| amount != 0)
}

// A negative balance means that a stack left the observed stores. It could still
// exist in an untracked inventory or entity. Never mint a replacement for it.
pub fn missing_destination(deltas: &[Delta]) -> bool {
    net_counts(deltas.iter().map(|d| (&d.before, &d.after))).any(|amount| amount < 0)
}
