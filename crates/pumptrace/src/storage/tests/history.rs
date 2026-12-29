use super::*;

#[test]
fn either_endpoint_selects_one_complete_transfer() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let left = place("Alex", [-3, 64, 2]).loc;
    let right = place("Alex", [-2, 64, 2]).loc;
    let chest = Store::Container(left.clone(), "minecraft:chest".into());
    let hopper = Store::Container(right.clone(), "minecraft:hopper".into());
    let player = Store::Player("Alex".into());
    let ender = Store::Ender("Alex".into());
    db.append(&[
        transfer(&left, &player, &chest)?,
        transfer(&left, &chest, &hopper)?,
        transfer(&right, &ender, &player)?,
    ])?;
    let inventory = Filter::parse("u:alex t:1m r:0 at:-3,64,2 a:inventory i:apple", true)
        .map_err(anyhow::Error::msg)?;
    let selected = db.select(&inventory, 160, 10, true, None)?;
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, 1);
    let Change::Items(slots) = &selected[0].change else {
        anyhow::bail!("expected a transfer");
    };
    assert_eq!(slots.len(), 2);
    assert!(
        slots
            .iter()
            .any(|d| d.store == player && d.before.is_some() && d.after.is_none())
    );
    assert!(slots.iter().any(|d| d.store == chest
        && d.before.is_none()
        && d.after.as_ref().is_some_and(|s| s.count == 3)));

    let mut inspect = Filter {
        inspect: true,
        at: Some(right.xyz),
        world: Some(right.world),
        ..Filter::default()
    };
    let ids = |filter: &Filter| -> Result<Vec<i64>> {
        Ok(db
            .select(filter, 160, 10, false, None)?
            .iter()
            .map(|e| e.id)
            .collect())
    };
    assert_eq!(ids(&inspect)?, [2]);
    inspect.radius = Some(1);
    assert_eq!(ids(&inspect)?, [2, 1]);
    inspect.block = Some("minecraft:hopper".into());
    assert_eq!(ids(&inspect)?, [2]);
    inspect.world = Some("nether".into());
    assert!(ids(&inspect)?.is_empty());
    Ok(())
}

#[test]
fn interrupted_transfer_and_replaced_container_guard_replay() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let first = place("Alex", [0, 60, 3]);
    let loc = first.loc.clone();
    let chest = Store::Container(loc.clone(), "minecraft:chest".into());
    let player = Store::Player("Alex".into());
    db.append(&[first, transfer(&loc, &player, &chest)?])?;
    let batch = db.begin(101, "op", "op", None, [2].into_iter())?;
    assert!(!db.slot_current(&player, 1, &[2], None, None)?);
    assert!(db.slot_current(&chest, 0, &[2], None, Some(batch))?);
    assert!(db.pending_store(&chest)?);
    assert!(db.current(&loc, &[1], None, None)?);
    db.finish(batch, None, &[(2, true)])?;
    assert!(!db.pending_store(&chest)?);
    assert!(db.slot_current(&player, 1, &[2], Some(batch), None)?);
    assert!(!db.slot_current(&chest, 0, &[2], None, None)?);
    let restore = db.begin(102, "op", "op", Some(batch), [2].into_iter())?;
    assert!(db.slot_current(&chest, 0, &[2], Some(batch), Some(restore))?);
    db.finish(restore, Some(batch), &[(2, true)])?;
    db.append(&[transfer(&loc, &player, &Store::Ender("Alex".into()))?])?;
    assert!(!db.slot_current(&player, 1, &[2], None, None)?);
    assert!(db.slot_current(&player, 1, &[3, 2], None, None)?);
    assert!(db.slot_current(&chest, 0, &[2], None, None)?);
    db.append(&[place("Bob", loc.xyz)])?;
    assert!(!db.slot_current(&chest, 0, &[2], None, None)?);
    Ok(())
}

#[test]
fn interrupted_batch_and_newer_replacement_block_replay() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let xyz = [-1, 66, -17];
    let first = place("Alex", xyz);
    let loc = first.loc.clone();
    db.append(&[first])?;
    let batch = db.begin(101, "op", "op", None, [1].into_iter())?;
    assert!(!db.current(&loc, &[1], None, None)?);
    assert!(db.current(&loc, &[1], None, Some(batch))?);
    db.finish(batch, None, &[(1, true)])?;
    assert!(db.current(&loc, &[1], Some(batch), None)?);
    db.append(&[place("Bob", xyz)])?;
    assert!(!db.current(&loc, &[1], Some(batch), None)?);
    let rollback = db.begin(102, "op", "op", None, [2].into_iter())?;
    db.finish(rollback, None, &[(2, true)])?;
    let restore = db.begin(103, "op", "op", Some(batch), [1].into_iter())?;
    db.finish(restore, Some(batch), &[(1, true)])?;
    assert!(db.current(&loc, &[1], None, None)?);
    assert!(
        db.select(&Filter::default(), 104, 10, false, Some(batch))?
            .is_empty()
    );
    Ok(())
}

#[test]
fn an_older_unconfirmed_debit_blocks_a_newer_slot_suffix() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let a = Store::Player("Alex".into());
    let b = Store::Ender("Alex".into());
    let loc = place("Alex", [1, 2, 3]).loc;
    let pending = db.stage_inventory(transfer(&loc, &a, &b)?)?;
    db.append(&[transfer(&loc, &a, &b)?])?;
    assert!(!db.slot_current(&a, 1, &[2], None, None)?);
    db.confirm_inventory(pending)?;
    assert!(db.slot_current(&a, 1, &[2], None, None)?);
    Ok(())
}

#[test]
fn replay_checks_the_whole_inventory_for_unsettled_writes() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    check_store_guard(&mut db)
}

pub(in crate::storage) fn check_store_guard(db: &mut Journal) -> Result<()> {
    let loc = place("Alex", [1, 64, 1]).loc;
    let alex = Store::Player("Alex".into());
    let other = Store::Player("Other".into());
    let ender = Store::Ender("Alex".into());
    db.append(&[transfer(&loc, &alex, &other)?])?;
    let first = db.stats()?.0;
    // Slot 1 is unchanged while the same inventory awaits a credit to slot 0.
    let staged = db.stage_inventory(transfer(&loc, &ender, &alex)?)?;
    assert!(!db.slot_current(&alex, 1, &[first], None, None)?);
    assert!(db.slot_current(&other, 0, &[first], None, None)?);
    db.confirm_inventory(staged)?;
    assert!(db.slot_current(&alex, 1, &[first], None, None)?);

    let batch = db.begin(102, "op", "op", None, [staged].into_iter())?;
    assert!(!db.slot_current(&alex, 1, &[first], None, None)?);
    assert!(db.slot_current(&alex, 0, &[staged], None, Some(batch))?);
    db.finish(batch, None, &[(staged, false)])?;
    assert!(db.slot_current(&alex, 1, &[first], None, None)?);
    Ok(())
}
