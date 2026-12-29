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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debit_only_takes_changed_stacks_and_preserves_components() -> anyhow::Result<()> {
        let named: Option<Stack> = serde_json::from_str(
            r#"{"name":"minecraft:stone","count":3,"components":{"minecraft:custom_name":{"String":"A"}}}"#,
        )?;
        let ordinary: Option<Stack> =
            serde_json::from_str(r#"{"name":"minecraft:stone","count":3}"#)?;
        let mut before = vec![named.clone(), ordinary.clone(), None];
        let mut after = vec![None, ordinary.clone(), named.clone()];
        assert!(same_totals(&before, &after));
        after[2] = ordinary.clone();
        assert!(!same_totals(&before, &after));
        after[2] = named.clone();

        let store = Store::Player("a".into());
        let changes = take_deltas(&store, &mut before, &after).collect::<Vec<_>>();
        assert_eq!(before, [None, ordinary, None]);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].slot, 0);
        assert_eq!(changes[0].before, named);
        assert_eq!(changes[1].slot, 2);
        assert_eq!(changes[1].after, named);
        assert!(!changes_totals(changes.iter()));
        Ok(())
    }
}
