//! Run with PUMPTRACE_TEST_JOURNAL pointing to a test directory containing config.toml.
use super::tests::{matching, place, transfer};
use super::*;
use anyhow::Context;
use std::{env, fs, path::PathBuf, sync::Arc, thread};

#[test]
#[ignore = "requires a dedicated, empty MySQL or PostgreSQL test database"]
fn remote_journal() -> Result<()> {
    let dir = PathBuf::from(env::var("PUMPTRACE_TEST_JOURNAL")?);
    let cfg: crate::service::Config =
        toml::from_str(&fs::read_to_string(dir.join("config.toml"))?)?;
    ensure!(
        !matches!(cfg.database, DatabaseConfig::Sqlite {}),
        "remote database required"
    );
    let mut db = Journal::connect(&dir, &cfg.database)?;
    ensure!(db.stats()? == (0, 0, 0, 0), "test database must be empty");
    crate::offline::tests::exercise(&db)?;
    let block = place("Alex", [1, 2, 3]);
    let loc = block.loc.clone();
    let store = Store::Container(loc.clone(), "minecraft:chest".into());
    let held = Store::Player("Alex".into());
    let transfer = transfer(&loc, &held, &store)?;
    let chat = Edit {
        action: Action::Chat,
        change: Change::Audit("Test_% 中文 🌱".into()),
        ..place("Alex", [1, 2, 3])
    };
    db.append(&[block, transfer, chat])?;
    let page = Filter::parse("b:stone", false).map_err(anyhow::Error::msg)?;
    assert_eq!(db.select(&page, 110, 1, false, None)?[0].id, 1);
    assert_eq!(matching(&db, "u:Alex i:apple", false)?, [2]);
    let global = Filter::parse("u:Alex,Sam i:apple", false).map_err(anyhow::Error::msg)?;
    assert_eq!(db.report(&global, 10, false)?.0, 1);
    let page = db.select(&global, 110, 1, false, None)?;
    assert_eq!(page.len(), 1);
    let Change::Items(slots) = &page[0].change else {
        anyhow::bail!("a resource page must contain the complete transaction");
    };
    assert_eq!(slots.len(), 2);
    assert_eq!(slots[0].store, store);
    assert_eq!(slots[1].store, held);
    assert_eq!(matching(&db, "a:chat f:test_%", true)?, [3]);
    assert_eq!(matching(&db, "a:+container u:alex i:apple", false)?, [2]);
    let mut filter = Filter::parse("u:Alex i:apple", false).map_err(anyhow::Error::msg)?;
    filter.at = Some([1, 2, 2]);
    filter.radius = Some(1);
    // Also exercise a prepared endpoint query without a resource constraint.
    let nearby = Filter::parse("a:container at:1,2,3 r:0", false).map_err(anyhow::Error::msg)?;
    for selection in [filter, nearby] {
        assert_eq!(
            db.report(&selection, 10, true)?,
            (
                1,
                vec![(
                    "Alex".into(),
                    "container".into(),
                    "minecraft:apple".into(),
                    3
                )]
            )
        );
    }
    assert!(db.slot_current(&store, 0, &[2], None, None)?);
    let queued = db.enqueue(110, "Op", "op", None, [2].into_iter(), "Alex")?;
    assert_eq!(db.waiting("Alex")?, Some(queued));
    assert_eq!(db.queued_edits(queued)?.1.len(), 1);
    assert!(db.pending_store(&store)?);
    assert!(db.claim(queued, "Alex")?);
    db.finish(queued, None, &[(2, true)])?;
    let restore = db.begin(111, "Op", "op", Some(queued), [2].into_iter())?;
    db.finish(restore, Some(queued), &[(2, true)])?;
    assert!(db.current(&loc, &[1], None, None)?);
    assert_eq!(db.recent(2)?.len(), 2);
    assert!(db.finish(restore, Some(queued), &[(2, true)]).is_err());
    let config = Arc::new(cfg.database);
    let mut workers = Vec::new();
    for n in 0..8 {
        let config = config.clone();
        let dir = dir.clone();
        workers.push(thread::spawn(move || -> Result<()> {
            let mut worker = Journal(config.connect(&dir)?, Default::default());
            let edits = (0..256)
                .map(|i| place("Concurrent", [n, 10, i]))
                .collect::<Vec<_>>();
            worker.append(&edits)
        }));
    }
    for worker in workers {
        worker.join().ok().context("writer stopped")??
    }
    assert_eq!(db.stats()?, (2051, 0, 0, 0));
    let global = Filter::parse("u:concurrent i:stone", false).map_err(anyhow::Error::msg)?;
    assert_eq!(db.report(&global, 10, false)?.0, 2048);
    assert_eq!(
        db.select(&Filter::default(), 150, 512, false, None)?.len(),
        513
    );
    tests::history::check_store_guard(&mut db)?;
    holds::tests::exercise(&mut db)?;
    purge::tests::exercise(&mut db)
}
