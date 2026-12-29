use super::*;

#[test]
fn mixed_actor_filters_bind_names_and_uuids_with_other_conditions() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let mut alex = place("Alex", [0, 64, 0]);
    alex.uuid = "00112233-4455-6677-8899-aabbccddeeff".into();
    let old = Edit {
        uuid: alex.uuid.clone(),
        ..place("OldName", [1, 64, 1])
    };
    db.append(&[
        old,
        alex,
        place("Sam", [2, 64, 1]),
        place("Kim", [3, 64, 1]),
    ])?;
    assert_eq!(
        matching(
            &db,
            "a:place u:Sam,00112233-4455-6677-8899-AABBCCDDEEFF e:u:Alex i:stone",
            false
        )?,
        [3, 1]
    );
    assert_eq!(
        matching(&db, "e:00112233-4455-6677-8899-aabbccddeeff,u:sam", false)?,
        [4]
    );
    Ok(())
}

#[test]
fn audit_prefixes_are_literal_and_permissions_apply_before_filtering() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let audit = |action, text: &str| Edit {
        action,
        change: Change::Audit(text.into()),
        ..place("Alex", [0, 64, 0])
    };
    db.append(&[
        audit(Action::Session, "login"),
        audit(Action::Chat, "open 10%"),
        audit(Action::Chat, "open 100"),
        sign(
            [0, 64, 0],
            "minecraft:oak_sign",
            "back\nopen 10% | shopping\nline\n\n",
        ),
        audit(Action::Command, "/say hello"),
        audit(Action::Interact, "minecraft:lever"),
        audit(Action::Spawn, "minecraft:cow some-id"),
    ])?;
    assert_eq!(matching(&db, "", false)?, [7, 6, 1]);
    assert!(matching(&db, "f:open", false)?.is_empty());
    assert_eq!(matching(&db, "f:open 10%,/say,-/say", true)?, [4, 2]);
    assert_eq!(matching(&db, "a:sign f:LiNe", true)?, [4]);
    let mut inspect = Filter {
        inspect: true,
        at: Some([0, 64, 0]),
        ..Filter::default()
    };
    assert_eq!(db.report(&inspect, 10, false)?.0, 1);
    inspect.sensitive = true;
    let rows = db.select(&inspect, 160, 10, false, None)?;
    assert_eq!(rows.iter().map(|e| e.id).collect::<Vec<_>>(), [6, 4]);
    let mut signs = Filter::parse("u:Alex t:2m r:0 at:0,64,0 a:sign f:line", true)
        .map_err(anyhow::Error::msg)?;
    signs.sensitive = true;
    let preview = db.select(&signs, 160, 10, true, None)?;
    assert_eq!(preview.len(), 1);
    let Change::Block { before, after, .. } = &preview[0].change else {
        anyhow::bail!("sign preview must contain both snapshots");
    };
    assert_eq!(before.sign.as_deref(), Some([1].as_slice()));
    assert_eq!(after.sign.as_deref(), Some([2].as_slice()));
    assert!(matching(&db, "a:sign f:pen", true)?.is_empty());
    assert!(matching(&db, "a:sign f:shopping", true)?.is_empty());
    assert_eq!(matching(&db, "a:click i:button,lever", false)?, [6]);
    assert_eq!(matching(&db, "a:spawn i:cow", false)?, [7]);
    assert_eq!(matching(&db, "a:+session", false)?, [1]);
    let mut filter = Filter::parse("f:open,/say u:alex", false).map_err(anyhow::Error::msg)?;
    assert_eq!(db.report(&filter, 10, false)?.0, 0);
    assert!(db.report(&filter, 10, true)?.1.is_empty());
    filter.sensitive = true;
    let (count, groups) = db.report(&filter, 10, true)?;
    assert_eq!(count, 4);
    assert_eq!(groups.len(), 3);
    Ok(())
}

#[test]
fn directional_lookup_matches_the_affected_side_and_ignores_slot_reordering() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    let loc = place("Alex", [1, 64, 1]).loc;
    let player = Store::Player("Alex".into());
    let chest = Store::Container(loc.clone(), "minecraft:chest".into());
    let hopper = Store::Container(place("Alex", [2, 64, 1]).loc, "minecraft:hopper".into());
    db.append(&[
        transfer(&loc, &player, &chest)?,
        transfer(&loc, &chest, &hopper)?,
        transfer(&loc, &player, &player)?,
        place("Bob", loc.xyz),
        place("Alex", loc.xyz),
    ])?;
    let ids = |input| matching(&db, input, false);
    assert_eq!(
        ids("a:+container b:chest,barrel i:apple,carrot at:1,64,1")?,
        [1]
    );
    let write = |input| -> Result<Vec<Edit>> {
        let filter = Filter::parse(input, true).map_err(anyhow::Error::msg)?;
        db.select(&filter, 160, 10, true, None)
    };
    let rows = write("a:+container u:Alex i:apple at:1,64,1 r:0 t:5m")?;
    assert_eq!(rows.len(), 1);
    assert!(matches!(&rows[0].change,Change::Items(deltas) if deltas.len()==2));
    assert_eq!(write("a:-item u:Alex i:apple at:1,64,1 r:0 t:5m")?.len(), 1);
    assert_eq!(write("u:Bob,Alex i:stone at:1,64,1 r:0 t:5m")?.len(), 2);
    assert_eq!(ids("i:stone,apple")?, [5, 4, 3, 2, 1]);
    assert_eq!(ids("a:-container at:1,64,1")?, [2]);
    assert!(ids("a:-container at:2,64,1")?.is_empty());
    assert_eq!(ids("a:+container at:2,64,1")?, [2]);
    assert_eq!(ids("a:-inventory u:Alex,Bob i:apple")?, [1]);
    assert!(ids("a:+item i:apple")?.is_empty());
    assert_eq!(ids("e:hopper,u:Bob,stone t:1m-2m")?, [3, 1]);
    assert_eq!(ids("a:block i:dirt,stone u:bob,alex e:u:Alex")?, [4]);
    assert!(ids("t:1s-59s")?.is_empty());
    Ok(())
}

#[test]
fn selection_obeys_spherical_boundary_and_page_order() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    db.append(&[
        place("Alex", [-5, 64, 4]),
        place("Bob", [-2, 64, 0]),
        place("Alex", [-5, 65, 4]),
        place("Alex", [-2, 64, 0]),
    ])?;
    let mut filter = Filter::parse("u:alex at:-2,64,0 r:5 t:1m b:stone a:place", false)
        .map_err(anyhow::Error::msg)?;
    let ids = |f: &Filter| -> Result<Vec<i64>> {
        Ok(db
            .select(f, 160, 1, false, None)?
            .iter()
            .map(|e| e.id)
            .collect())
    };
    assert_eq!(ids(&filter)?, [4, 1]);
    filter.page = 2;
    assert_eq!(ids(&filter)?, [1]);
    assert!(db.select(&filter, 161, 1, false, None)?.is_empty());
    Ok(())
}
