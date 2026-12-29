use super::Transfer;
use crate::{
    filter::Action,
    items::{self, Stack},
    storage::{Change, Delta, Edit, Location, Store},
};
use anyhow::{Context, Result};

fn edit(id: i64, slot: usize, before: Option<Stack>, after: Option<Stack>) -> Edit {
    Edit {
        id,
        time: 0,
        player: "Alex".into(),
        uuid: "a".into(),
        loc: Location {
            world: "world".into(),
            xyz: [1, 2, 3],
        },
        action: Action::Inventory,
        change: Change::Items(vec![Delta {
            ground_xyz: None,
            store: Store::Player("a".into()),
            slot,
            before,
            after,
        }]),
        rolled_by: None,
    }
}

#[test]
fn each_drop_needs_its_own_matching_ground_stack() -> Result<()> {
    let item: Stack = serde_json::from_str(r#"{"name":"minecraft:diamond","count":7}"#)?;
    let drop = |ground: Option<Stack>| {
        let mut entry = edit(3, 1, Some(item.clone()), None);
        entry.action = Action::Drop;
        if let Change::Items(slots) = &mut entry.change
            && ground.is_some()
        {
            slots.push(Delta {
                ground_xyz: Some([1, 2, 3]),
                store: Store::Ground("ground".into()),
                slot: 0,
                before: None,
                after: ground,
            });
        }
        entry
    };
    let mut wrong = item.clone();
    wrong.count = 6;
    assert!(Transfer::new(vec![drop(None)], false).is_none());
    assert!(Transfer::new(vec![drop(Some(wrong))], true).is_none());
    let complete = Transfer::new(vec![drop(Some(item.clone()))], false).context("linked drop")?;
    assert!(!complete.changes_totals());
    Ok(())
}

#[test]
fn a_balanced_batch_cannot_hide_unpaired_ground_movements() -> Result<()> {
    let diamond: Stack = serde_json::from_str(r#"{"name":"minecraft:diamond","count":1}"#)?;
    let stack = |count| {
        let mut item = diamond.clone();
        item.count = count;
        item
    };
    let ground = |id: &str, count, next| Delta {
        store: Store::Ground(id.into()),
        ground_xyz: Some([2, 64, 3]),
        slot: 0,
        before: (count != 0).then(|| stack(count)),
        after: (next != 0).then(|| stack(next)),
    };
    let lost = Delta {
        store: Store::Player("a".into()),
        ground_xyz: None,
        ..ground("x", 7, 0)
    };
    let dropped = ground("first", 0, 7);
    let mut death = vec![lost.clone(), dropped];
    assert!(Transfer::linked(Action::Death, &death));
    death.push(Delta { slot: 2, ..lost });
    assert!(!Transfer::linked(Action::Death, &death));

    let merged = [ground("first", 7, 9), ground("other", 2, 0)];
    assert!(Transfer::linked(Action::Merge, &merged));
    // Even balanced stacks cannot exchange components between entity UUIDs.
    let named: Stack = serde_json::from_str(
        r#"{"name":"minecraft:diamond","count":2,"components":{"minecraft:custom_name":{"String":"Alex"}}}"#,
    )?;
    let mut exchanged = [ground("first", 7, 2), ground("other", 2, 7)];
    exchanged[0].after = Some(named.clone());
    exchanged[1].before = Some(named);
    assert!(!items::changes_totals(exchanged.iter()));
    assert!(!Transfer::linked(Action::Merge, &exchanged));
    assert!(!Transfer::linked(
        Action::Merge,
        &[ground("other", 2, 0), ground("new", 0, 2)]
    ));
    let loc = Location {
        world: "w".into(),
        xyz: [2, 63, 3],
    };
    let hopper = |n| Delta {
        store: Store::Container(loc.clone(), "minecraft:hopper".into()),
        ground_xyz: None,
        ..ground("s", 61, n)
    };
    let suction = [ground("first", 9, 6), hopper(64)];
    assert!(Transfer::linked(Action::Hopper, &suction));
    assert!(!Transfer::linked(Action::Hopper, &merged));
    assert!(!Transfer::linked(Action::Merge, &suction));
    // One too many diamonds at merge, one too few at pickup. Net amount is
    // still zero, but neither event can authorize a write.
    let mut merge = edit(5, 0, None, None);
    merge.action = Action::Merge;
    merge.change = Change::Items(vec![ground("first", 7, 10), ground("other", 2, 0)]);
    let mut absorb = edit(6, 0, None, None);
    absorb.action = Action::Hopper;
    absorb.change = Change::Items(vec![ground("first", 10, 6), hopper(64)]);
    assert!(Transfer::new(vec![absorb, merge], false).is_none());
    Ok(())
}

#[test]
fn unknown_withdrawals_cannot_be_refunded_as_inventory_changes() -> Result<()> {
    let one: Stack = serde_json::from_str(r#"{"name":"minecraft:diamond","count":1}"#)?;
    let loss = || edit(2, 0, Some(one.clone()), None);
    let gain = || edit(1, 0, None, Some(one.clone()));
    assert!(Transfer::new(vec![loss()], false).is_none());
    assert!(Transfer::new(vec![loss(), gain()], false).is_none());
    assert!(Transfer::new(vec![gain()], false).is_some());
    assert!(Transfer::new(vec![gain()], true).is_some());
    Ok(())
}

#[test]
fn slot_chains_run_in_opposite_directions_and_reject_gaps() -> Result<()> {
    let one: Stack = serde_json::from_str(r#"{"name":"minecraft:diamond","count":1}"#)?;
    let mut two = one.clone();
    two.count = 2;
    let rows = || {
        vec![
            edit(9, 2, Some(one.clone()), Some(two.clone())),
            edit(3, 2, None, Some(one.clone())),
        ]
    };
    for restore in [false, true] {
        let transfer = Transfer::new(rows(), restore).context("continuous chain")?;
        let (slot, ids) = transfer.slots.values().next().context("changed slot")?;
        assert_eq!(ids, &[9, 3]);
        assert_eq!(slot.before.as_ref(), (!restore).then_some(&two));
        assert_eq!(slot.after.as_ref(), restore.then_some(&two));
        assert!(transfer.changes_totals());
    }
    let gap = vec![
        edit(9, 2, Some(one.clone()), None),
        edit(3, 2, None, Some(two)),
    ];
    assert!(Transfer::new(gap, false).is_none());
    assert!(Transfer::new(vec![edit(1, items::CURSOR, None, Some(one))], false).is_none());
    Ok(())
}

#[test]
fn recovery_requires_the_original_receipt_and_preserves_other_slots() -> Result<()> {
    let reconcile = |id: &str,
                     hold: &crate::storage::Hold,
                     slots: &items::Slots|
     -> Result<Option<items::Slots>> {
        let mut next = slots.clone();
        super::recover::reconcile(id, hold, true, &mut next)?;
        Ok((next != *slots).then_some(next))
    };
    use crate::storage::Hold;
    let old: Stack = serde_json::from_str(r#"{"name":"minecraft:diamond","count":9}"#)?;
    let mut new = old.clone();
    new.count = 2;
    let mut hold = Hold {
        edit: 1,
        token: "token".into(),
        batch: None,
        delivering: false,
        rescue: None,
        witness: None,
        deltas: vec![Delta {
            ground_xyz: None,
            store: Store::Ender("a".into()),
            slot: 1,
            before: Some(old.clone()),
            after: Some(new.clone()),
        }],
    };
    let receipt = Stack::receipt("token", "a", 1, true);
    let slots = vec![Some(new.clone()), Some(receipt)];
    let original = vec![Some(new.clone()), Some(old.clone())];
    assert_eq!(reconcile("a", &hold, &slots)?, Some(original.clone()));
    assert!(reconcile("a", &hold, &original)?.is_none());
    hold.delivering = true;
    let delivered = vec![Some(new.clone()), Some(new)];
    assert_eq!(reconcile("a", &hold, &slots)?, Some(delivered.clone()));
    assert!(reconcile("a", &hold, &delivered)?.is_none());
    assert!(reconcile("b", &hold, &slots).is_err());
    for wrong in [
        None,
        Some(old),
        Some(Stack::receipt("wrong", "a", 1, true)),
        Some(Stack::receipt("token", "b", 1, true)),
        Some(Stack::receipt("token", "a", 0, true)),
        Some(Stack::receipt("token", "a", 1, false)),
    ] {
        assert!(reconcile("a", &hold, &vec![None, wrong]).is_err());
    }
    // An intermediate owner with no net change never got a receipt.
    hold.deltas[0].after = hold.deltas[0].before.clone();
    assert!(reconcile("a", &hold, &slots).is_err());
    assert!(reconcile("a", &hold, &original)?.is_none());
    hold.deltas[0].after = None;
    assert_eq!(
        reconcile("a", &hold, &slots)?,
        Some(vec![slots[0].clone(), None])
    );
    Ok(())
}
