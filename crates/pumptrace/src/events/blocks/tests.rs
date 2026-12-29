use super::*;
use crate::storage::{Delta, Store};

#[test]
fn queued_items_follow_the_store_and_block_changes_invalidate_containers() -> anyhow::Result<()> {
    let mut capture = Capture::default();
    let loc = Location {
        world: "overworld".into(),
        xyz: [3, 64, 7],
    };
    let player = Store::Player("alex".into());
    let chest = Store::Container(loc.clone(), "minecraft:chest".into());
    capture.enqueue(Edit {
        id: 0,
        time: 100,
        player: "Alex".into(),
        uuid: "alex".into(),
        loc: loc.clone(),
        action: Action::Inventory,
        change: Change::Items(vec![Delta {
            ground_xyz: None,
            store: player.clone(),
            slot: 0,
            before: None,
            after: Some(serde_json::from_str(
                r#"{"name":"minecraft:apple","count":1}"#,
            )?),
        }]),
        rolled_by: None,
    });
    assert!(capture.contains_store(&player));
    assert!(!capture.contains_store(&Store::Ender("alex".into())));
    assert!(!capture.contains(&loc));
    assert!(!capture.contains_store(&chest));

    capture.pending.insert(
        loc,
        Pending {
            time: 101,
            order: 2,
            player: "#block_explosion".into(),
            uuid: String::new(),
            action: Action::Explosion,
            expected: Expected::Changed(None),
            drops: loot::Drops::None,
            wait_ticks: 0,
            verified: None,
            before: State {
                name: "minecraft:chest".into(),
                props: vec![],
                sign: None,
                container: None,
            },
        },
    );
    assert!(capture.contains_store(&chest));
    Ok(())
}

#[test]
fn unloading_during_loot_wait_preserves_only_verified_history() {
    let mut capture = Capture::default();
    let loc = Location {
        world: "overworld".into(),
        xyz: [3, 64, 7],
    };
    let state = |name: &str| State {
        name: name.to_owned(),
        props: vec![],
        sign: None,
        container: None,
    };
    let pending = |verified| Pending {
        time: 101,
        order: 2,
        player: "#destroy".into(),
        uuid: String::new(),
        action: Action::Natural,
        expected: Expected::Removed,
        drops: loot::Drops::Awaiting,
        wait_ticks: 1,
        before: state("minecraft:oak_leaves"),
        verified,
    };
    capture.unavailable(loc.clone(), pending(None));
    assert_eq!(capture.lost.unloaded.0, 1);
    assert!(capture.ready.is_empty());
    let air = state("minecraft:air");
    capture.unavailable(loc, pending(Some(Box::new(air.clone()))));
    assert_eq!(capture.lost.total(), 1);
    assert!(matches!(
        &capture.ready[..],
        [Edit { change: Change::Block { after, loot: crate::storage::Loot::Unresolved, .. }, .. }] if *after == air
    ));
}
