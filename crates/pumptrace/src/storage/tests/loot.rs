use super::*;

fn mined(loot: Loot) -> Edit {
    let mut edit = place("Alex", [1, 64, 1]);
    edit.action = Action::Break;
    if let Change::Block {
        before,
        after,
        loot: saved,
        ..
    } = &mut edit.change
    {
        std::mem::swap(before, after);
        before.name = "minecraft:oak_leaves".into();
        *saved = loot;
    }
    edit
}

fn block_drop() -> Result<Delta> {
    Ok(Delta {
        ground_xyz: Some([1, 64, 1]),
        store: Store::Ground("00112233-4455-6677-8899-aabbccddeeff".into()),
        slot: 0,
        before: None,
        after: Some(stack("minecraft:apple", 3)?),
    })
}

#[test]
fn mined_loot_shares_history_with_pickup_but_counts_as_one_block() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let drop = block_drop()?;
    let ground = drop.store.clone();
    let broken = mined(Loot::Linked(vec![drop]));
    let mut pickup = transfer(&broken.loc, &ground, &Store::Player("Alex".into()))?;
    pickup.action = Action::Pickup;
    db.append(&[broken, pickup])?;
    assert_eq!(matching(&db, "i:apple", false)?, [2, 1]);
    assert_eq!(matching(&db, "a:item i:apple", false)?, [2]);
    assert!(matching(&db, "a:break i:apple", false)?.is_empty());
    let filter =
        Filter::parse("a:break i:oak_leaves e:apple", false).map_err(anyhow::Error::msg)?;
    assert_eq!(
        db.report(&filter, 10, true)?.1,
        [(
            "Alex".into(),
            "break".into(),
            "minecraft:oak_leaves".into(),
            1
        )]
    );
    assert!(!db.slot_current(&ground, 0, &[1], None, None)?);
    let batch = db.begin(101, "op", "op", None, [2].into_iter())?;
    db.finish(batch, None, &[(2, true)])?;
    assert!(db.slot_current(&ground, 0, &[1], None, None)?);
    Ok(())
}

#[test]
fn partial_or_misdirected_loot_cannot_be_read_as_a_drop_free_break() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let mut invalid = block_drop()?;
    invalid.before = invalid.after.clone();
    assert!(db.append(&[mined(Loot::Linked(vec![invalid]))]).is_err());
    db.append(&[
        mined(Loot::Linked(vec![block_drop()?])),
        mined(Loot::Unresolved),
    ])?;
    let read = || db.select(&Filter::default(), 101, 10, true, None);
    let rows = read()?;
    assert!(matches!(
        &rows[0].change,
        Change::Block {
            loot: Loot::Unresolved,
            ..
        }
    ));
    assert!(
        matches!(&rows[1].change, Change::Block{loot: Loot::Linked(drops),..} if drops.len()==1)
    );
    db.0.execute("UPDATE item_slots SET x=42", &[])?;
    assert!(read().is_err());
    db.0.execute("DELETE FROM item_slots", &[])?;
    assert!(read().is_err());
    Ok(())
}

#[test]
fn merge_and_hopper_preserve_each_ground_position_for_restore() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let source = Store::Ground("source".into());
    let target = Store::Ground("target".into());
    let loc = place("Alex", [0, 65, 0]).loc;
    let hopper = place("Alex", [0, 64, 0]).loc;
    let mut merge = transfer(&loc, &source, &target)?;
    merge.action = Action::Merge;
    let Change::Items(slots) = &mut merge.change else {
        anyhow::bail!("expected a merge");
    };
    slots[0].ground_xyz = Some([1, 65, 0]);
    slots[1].before = Some(stack("minecraft:apple", 2)?);
    slots[1].after = Some(stack("minecraft:apple", 5)?);
    let container = Store::Container(hopper.clone(), "minecraft:hopper".into());
    let mut pickup = transfer(&hopper, &target, &container)?;
    pickup.action = Action::Hopper;
    let Change::Items(slots) = &mut pickup.change else {
        anyhow::bail!("expected a pickup");
    };
    slots[0].ground_xyz = Some(loc.xyz);
    slots[0].before = Some(stack("minecraft:apple", 5)?);
    slots[0].after = Some(stack("minecraft:apple", 2)?);
    db.append(&[merge, pickup])?;
    assert_eq!(matching(&db, "a:merge at:1,65,0", false)?, [1]);
    assert_eq!(matching(&db, "a:hopper at:0,65,0", false)?, [2]);
    assert_eq!(matching(&db, "a:+container at:0,64,0", false)?, [2]);
    assert!(matching(&db, "a:+container at:0,65,0", false)?.is_empty());
    assert_eq!(
        db.report(&Filter::default(), 10, true)?.1,
        [
            ("Alex".into(), "hopper".into(), "minecraft:apple".into(), 3),
            ("Alex".into(), "merge".into(), "minecraft:apple".into(), 3)
        ]
    );
    assert!(!db.slot_current(&target, 0, &[1], None, None)?);
    let batch = db.begin(101, "op", "op", None, [2, 1].into_iter())?;
    db.finish(batch, None, &[(2, true), (1, true)])?;
    let rows = db.select(&Filter::default(), 102, 10, false, Some(batch))?;
    assert_eq!(rows.len(), 2);
    let (Change::Items(pickup), Change::Items(merge)) = (&rows[0].change, &rows[1].change) else {
        anyhow::bail!("expected complete ground transactions");
    };
    let position = |deltas: &[Delta], store: &Store| {
        deltas
            .iter()
            .find(|d| &d.store == store)
            .and_then(|d| d.ground_xyz)
    };
    assert_eq!(position(merge, &source), Some([1, 65, 0]));
    assert_eq!(position(merge, &target), Some(loc.xyz));
    assert_eq!(position(pickup, &target), Some(loc.xyz));
    assert!(
        pickup
            .iter()
            .any(|d| d.store == container && d.ground_xyz.is_none())
    );
    Ok(())
}

#[test]
fn ground_items_link_drops_and_pickups_without_becoming_personal_slots() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let first = place("Alex", [0, 64, 0]);
    let loc = first.loc.clone();
    let chest = Store::Container(loc.clone(), "minecraft:chest".into());
    let ground = Store::Ground("item".into());
    let mut drop = transfer(&loc, &chest, &ground)?;
    drop.action = Action::Drop;
    let mut pickup = transfer(&loc, &ground, &Store::Player("Alex".into()))?;
    pickup.action = Action::Pickup;
    db.append(&[first, drop, pickup])?;
    let ids = |input| -> Result<Vec<i64>> {
        let filter = Filter::parse(input, false).map_err(anyhow::Error::msg)?;
        Ok(db
            .select(&filter, 101, 10, false, None)?
            .iter()
            .map(|e| e.id)
            .collect())
    };
    assert_eq!(ids("a:container b:chest")?, [2]);
    assert_eq!(ids("a:inventory")?, [3]);
    assert_eq!(ids("a:drop i:apple")?, [2]);
    assert_eq!(ids("a:pickup i:apple")?, [3]);
    assert!(db.current(&loc, &[1], None, None)?);
    assert!(!db.slot_current(&ground, 0, &[2], None, None)?);
    assert!(db.slot_current(&ground, 0, &[3, 2], None, None)?);
    Ok(())
}
