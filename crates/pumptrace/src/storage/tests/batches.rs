use super::*;

#[test]
fn claiming_a_queued_batch_disables_retry_but_keeps_the_interruption_guard() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let loc = place("Alex", [1, 64, 1]).loc;
    let player = Store::Player("Alex".into());
    let ender = Store::Ender("Alex".into());
    db.append(&[
        transfer(&loc, &player, &ender)?,
        transfer(&loc, &ender, &player)?,
        place("Bob", loc.xyz),
    ])?;
    let batch = db.enqueue(101, "op", "op", None, [1, 2].into_iter(), "Alex")?;
    assert!(
        db.enqueue(102, "op", "op", None, [1].into_iter(), "Alex")
            .is_err()
    );
    assert_eq!(db.stats()?, (3, 2, 2, 0));
    assert_eq!(db.waiting("Alex")?, Some(batch));
    assert_eq!(db.stats()?.2, 2);
    assert!(!db.claim(batch, "Bob")?);
    let (_, edits) = db.queued_edits(batch)?;
    assert_eq!(edits.iter().map(|e| e.id).collect::<Vec<_>>(), [2, 1]);
    assert!(db.claim(batch, "Alex")?);
    assert!(!db.claim(batch, "Alex")?);
    assert!(!db.cancel_queue(batch)?);
    assert_eq!(db.queued(batch)?, None);
    assert_eq!(db.stats()?.2, 0);
    assert!(!db.slot_current(&player, 1, &[1], None, None)?);
    db.finish(batch, None, &[(1, true), (2, true)])?;

    let restore = db.enqueue(103, "op", "op", Some(batch), [2, 1].into_iter(), "Alex")?;
    assert_eq!(db.queued_edits(restore)?.0, Some(batch));
    assert!(db.cancel_queue(restore)?);
    assert!(!db.claim(restore, "Alex")?);
    assert_eq!(db.stats()?, (3, 0, 0, 0));
    assert!(db.slot_current(&player, 1, &[1], Some(batch), None)?);
    Ok(())
}

#[test]
fn replaying_an_acknowledged_append_cannot_duplicate_or_advance_the_sequence() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let entries = [place("Alex", [1, 2, 3]), place("Alex", [1, 2, 4])];
    let receipt = "ed29e85e-2540-4926-b9c4-26786126f015";
    db.append_batches(&entries, &[(0, receipt)])?;
    assert!(db.received(receipt)?);
    assert!(db.append_batches(&entries, &[(0, receipt)]).is_err());
    db.append(&[place("Steve", [2, 3, 4])])?;
    assert_eq!(matching(&db, "", false)?, [3, 2, 1]);
    Ok(())
}

#[test]
fn direct_inventory_intent_blocks_replay_until_confirmed() -> Result<()> {
    let db = Journal::open(Path::new(":memory:"))?;
    let a = Store::Player("Alex".into());
    let b = Store::Ender("Alex".into());
    let loc = place("Alex", [1, 2, 3]).loc;
    let make = || transfer(&loc, &a, &b);
    let first = db.stage_inventory(make()?)?;
    db.confirm_inventory(first)?;
    let second = db.stage_inventory(make()?)?;
    assert_eq!(db.stats()?, (1, 1, 0, 0));
    assert!(db.pending_store(&a)? && db.pending_store(&b)?);
    assert!(!db.slot_current(&a, 1, &[first], None, None)?);
    assert_eq!(matching(&db, "i:apple", false)?, [first]);
    db.confirm_inventory(second)?;
    assert!(db.confirm_inventory(second).is_err());
    assert!(!db.pending_store(&a)? && !db.pending_store(&b)?);
    assert_eq!(db.stats()?, (2, 0, 0, 0));
    assert_eq!(matching(&db, "i:apple", false)?, [second, first]);
    Ok(())
}

#[test]
fn failed_index_confirmation_keeps_both_inventories_under_review() -> Result<()> {
    let db = Journal::open(Path::new(":memory:"))?;
    let a = Store::Player("Alex".into());
    let b = Store::Player("Sam".into());
    let id = db.stage_inventory(transfer(&place("Alex", [1, 2, 3]).loc, &a, &b)?)?;
    db.0.execute_batch(
        "CREATE TRIGGER reject_confirmation BEFORE UPDATE OF visibility ON resource_hits
         BEGIN SELECT RAISE(ABORT, 'index unavailable'); END;",
    )?;
    assert!(db.confirm_inventory(id).is_err());
    assert!(db.pending_store(&a)? && db.pending_store(&b)?);
    assert_eq!(db.stats()?, (0, 1, 0, 0));
    let filter = Filter::parse("i:apple", false).map_err(anyhow::Error::msg)?;
    assert_eq!(db.report(&filter, 10, false)?.0, 0);
    assert!(matching(&db, "i:apple a:container", true)?.is_empty());
    db.0.execute_batch("DROP TRIGGER reject_confirmation")?;
    db.confirm_inventory(id)?;
    assert_eq!(db.report(&filter, 10, false)?.0, 1);
    Ok(())
}
