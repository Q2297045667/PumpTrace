use super::*;

#[test]
fn report_counts_one_death_and_each_transferred_item_once() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let loc = place("Alex", [1, 64, 1]).loc;
    let player = Store::Player("Alex".into());
    let mut death = transfer(&loc, &player, &Store::Ground("first".into()))?;
    death.action = Action::Death;
    let Change::Items(slots) = &mut death.change else {
        anyhow::bail!("expected a transfer");
    };
    slots.extend([
        Delta {
            ground_xyz: None,
            store: player,
            slot: 2,
            before: Some(stack("minecraft:carrot", 2)?),
            after: None,
        },
        Delta {
            ground_xyz: Some(loc.xyz),
            store: Store::Ground("second".into()),
            slot: 0,
            before: None,
            after: Some(stack("minecraft:carrot", 2)?),
        },
    ]);
    db.append(&[death, place("Bob", loc.xyz)])?;
    // An item filter selects a complete transaction, as it does for replay.
    let mut filter =
        Filter::parse("a:drop i:apple at:1,64,1", false).map_err(anyhow::Error::msg)?;
    assert_eq!(db.report(&filter, 1, false)?, (1, vec![]));
    let (count, rows) = db.report(&filter, 1, true)?;
    assert_eq!(count, 1);
    assert_eq!(
        rows,
        [
            ("Alex".into(), "death".into(), "minecraft:apple".into(), 3),
            ("Alex".into(), "death".into(), "minecraft:carrot".into(), 2)
        ]
    );
    filter.page = 2;
    assert_eq!(db.report(&filter, 1, true)?.1, rows[1..]);
    assert!(matching(&db, "a:death i:apple e:carrot", false)?.is_empty());
    Ok(())
}

#[test]
fn aggregate_cache_separates_permissions_pages_and_committed_history() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let mut filter = Filter::default();
    db.append(&[
        Edit {
            action: Action::Chat,
            change: Change::Audit("hello".into()),
            ..place("Alex", [0, 0, 0])
        },
        place("Steve", [0, 1, 0]),
    ])?;
    filter.sensitive = true;
    assert_eq!(db.report(&filter, 1, false)?, (2, vec![]));
    assert_eq!(db.report(&filter, 1, true)?.1[0].0, "Alex");
    filter.page = 2;
    assert_eq!(db.report(&filter, 1, true)?.1[0].0, "Steve");
    filter.sensitive = false;
    assert_eq!(db.report(&filter, 1, false)?, (1, vec![]));
    db.append(&[place("Alex", [0, 2, 0])])?;
    assert_eq!(db.report(&filter, 1, false)?, (2, vec![]));
    let id = db.stage_inventory(transfer(
        &place("Alex", [0, 0, 0]).loc,
        &Store::Player("Alex".into()),
        &Store::Ender("Alex".into()),
    )?)?;
    assert_eq!(db.report(&filter, 1, false)?.0, 2);
    db.confirm_inventory(id)?;
    assert_eq!(db.report(&filter, 1, false)?.0, 3);
    Ok(())
}

#[test]
fn resource_pages_counts_and_permissions_agree_with_full_history() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let a = Store::Player("Alex".into());
    let loc = place("Alex", [1, 2, 3]).loc;
    let b = Store::Container(loc.clone(), "minecraft:apple".into());
    let sign = sign(loc.xyz, "minecraft:apple", "front hidden");
    db.append(&[transfer(&loc, &a, &b)?, transfer(&loc, &a, &b)?, sign])?;
    let pending = db.stage_inventory(transfer(&loc, &a, &b)?)?;
    let mut f = Filter::parse("u:alex,Kim i:apple", false).map_err(anyhow::Error::msg)?;
    f.world = Some("overworld".into());
    f.min_age = Some(0);
    f.seconds = Some(i64::MAX);
    for (sensitive, expected) in [(false, 2), (true, 3)] {
        f.sensitive = sensitive;
        f.page = 2;
        assert_eq!(db.report(&f, 1, false)?.0, expected);
        assert_eq!(db.report(&f, 1, true)?.0, expected);
        assert_eq!(db.select(&f, 150, 1, false, None)?[0].id, expected - 1);
    }
    db.confirm_inventory(pending)?;
    assert_eq!(db.report(&f, 1, false)?.0, 4);
    assert_eq!(matching(&db, "b:apple", false)?, [4, 2, 1]);
    assert_eq!(matching(&db, "i:apple a:container", true)?, [4, 2, 1]);
    Ok(())
}

#[test]
fn natural_losses_group_by_removed_block_and_keep_both_search_keys() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let transition = |x, from: &str, to: &str| {
        let mut edit = place("#destroy", [x, 64, 0]);
        edit.action = Action::Natural;
        if let Change::Block { before, after, .. } = &mut edit.change {
            before.name = from.into();
            after.name = to.into();
        }
        edit
    };
    db.append(&[
        transition(0, "minecraft:fern", "minecraft:air"),
        transition(1, "minecraft:short_grass", "minecraft:air"),
        transition(2, "minecraft:fern", "minecraft:cave_air"),
        transition(3, "minecraft:lava", "minecraft:obsidian"),
    ])?;
    let filter = Filter::parse("a:natural", false).map_err(anyhow::Error::msg)?;
    let (count, groups) = db.report(&filter, 10, true)?;
    assert_eq!(count, 4);
    assert_eq!(
        groups
            .iter()
            .map(|g| (g.2.as_str(), g.3))
            .collect::<Vec<_>>(),
        [
            ("minecraft:fern", 2),
            ("minecraft:obsidian", 1),
            ("minecraft:short_grass", 1)
        ]
    );
    assert_eq!(matching(&db, "b:air", false)?, [2, 1]);
    assert_eq!(matching(&db, "a:natural b:fern", false)?, [3, 1]);
    assert_eq!(matching(&db, "b:lava", false)?, [4]);
    Ok(())
}

#[test]
fn block_audits_keep_the_target_in_summaries_without_inspecting_entities() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let audit = |action, detail: &str| Edit {
        action,
        change: Change::Audit(detail.into()),
        ..place("Alex", [1, 2, 3])
    };
    db.append(&[
        audit(Action::Interact, "minecraft:lever"),
        audit(Action::Interact, "minecraft:stone_button"),
        audit(Action::Interact, "minecraft:cow some-uuid"),
        audit(Action::Piston, "minecraft:sticky_piston extend facing=east"),
    ])?;
    let inspect = Filter {
        inspect: true,
        at: Some([1, 2, 3]),
        ..Filter::default()
    };
    let entries = db.select(&inspect, 160, 10, false, None)?;
    assert_eq!(entries.iter().map(|e| e.id).collect::<Vec<_>>(), [4, 2, 1]);
    assert!(entries.iter().all(|e| matches!(e.change, Change::Audit(_))));
    assert_eq!(matching(&db, "a:click b:cow", false)?, [3]);
    let (total, rows) = db.report(&inspect, 10, true)?;
    assert_eq!(total, 3);
    assert_eq!(
        rows.iter().map(|r| r.2.as_str()).collect::<Vec<_>>(),
        [
            "minecraft:lever",
            "minecraft:stone_button",
            "minecraft:sticky_piston"
        ]
    );
    Ok(())
}
