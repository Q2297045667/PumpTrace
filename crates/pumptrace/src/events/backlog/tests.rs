use super::*;
use crate::events::Capture;
use crate::{
    filter::Action,
    storage::{Change, Location},
};

fn edit(text: &str) -> Edit {
    Edit {
        id: 0,
        time: 100,
        player: "Alex".into(),
        uuid: "a".into(),
        loc: Location {
            world: "world".into(),
            xyz: [1, 2, 3],
        },
        action: Action::Chat,
        change: Change::Audit(text.into()),
        rolled_by: None,
    }
}

#[test]
fn a_full_queue_spills_only_the_oldest_batch_with_its_original_receipt() -> Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("saturation-test-{}", std::process::id()));
    let key = "33333333-3333-4333-8333-333333333333";
    let mut capture = Capture {
        disk: Backlog::open(&dir, "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into())?,
        ..Capture::default()
    };
    for _ in 0..crate::events::QUEUE_LIMIT {
        capture.enqueue(edit("first"));
    }
    capture.retry = Some((key.into(), WRITE_LIMIT));
    capture.enqueue(edit("last"));
    assert_eq!(capture.on_disk(), WRITE_LIMIT);
    assert_eq!(capture.lost.total(), 0);
    assert_eq!(capture.ready[0].id, WRITE_LIMIT as i64 + 1);
    assert_eq!(capture.backlog().0, crate::events::QUEUE_LIMIT + 1);
    let mut db = Journal::open(Path::new(":memory:"))?;
    capture.disk.recover(&mut db)?;
    assert!(db.received(key)?);
    assert_eq!(db.stats()?.0, WRITE_LIMIT as i64);
    fs::remove_dir(capture.disk.dir)?;
    fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn restart_recovers_an_uncommitted_suffix_without_repeating_the_prefix() -> Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("pending-test-{}", std::process::id()));
    let mut db = Journal::open(Path::new(":memory:"))?;
    let identity = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let first = "11111111-1111-4111-8111-111111111111";
    let second = "22222222-2222-4222-8222-222222222222";
    let third = "33333333-3333-4333-8333-333333333333";
    let mut disk = Backlog::open(&dir, identity.into())?;
    disk.store(&[edit("one")], first.into())?;
    disk.store(&[edit("two")], second.into())?;
    disk.store(&[edit("three")], third.into())?;
    let path = disk.files[2].path.clone();
    let bytes = fs::read(&path)?;
    db.append_batches(&[edit("one")], &[(0, first)])?;
    drop(disk);
    assert!(Backlog::open(&dir, second.into()).is_err());
    let mut reopened = Backlog::open(&dir, identity.into())?;
    reopened.recover(&mut db)?;
    assert_eq!(reopened.count, 2);
    assert_eq!(db.stats()?.0, 1);
    reopened.recover(&mut db)?;
    assert_eq!(db.stats()?.0, 3);
    assert!(db.received(second)? && db.received(third)?);
    assert_eq!(reopened.count, 0);

    // Simulate a crash between unlinking the two files in the same transaction.
    fs::write(path, bytes)?;
    let mut reopened = Backlog::open(&dir, identity.into())?;
    reopened.recover(&mut db)?;
    assert_eq!(reopened.count, 0);
    assert_eq!(db.stats()?.0, 3);
    fs::remove_dir(reopened.dir)?;
    fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn paused_writer_checkpoints_before_resume_and_recovers_after_restart() -> Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("paused-test-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let db = Journal::open(&dir.join("history.sqlite3"))?;
    db.identity(|| "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into())?;
    drop(db);
    let receipt = "11111111-1111-4111-8111-111111111111";
    {
        let trace = crate::Trace::open(&dir)?;
        let mut rt = trace.lock();
        rt.paused = true;
        rt.capture.enqueue(edit("paused"));
        rt.capture.retry = Some((receipt.into(), 1));
        rt.write_tick();
        assert_eq!(rt.capture.on_disk(), 1);
        assert!(rt.capture.failed);
        assert!(!rt.db.received(receipt)?);
    }
    {
        let trace = crate::Trace::open(&dir)?;
        let mut rt = trace.lock();
        rt.write_tick();
        assert!(rt.db.received(receipt)?);
        assert_eq!(rt.capture.backlog(), (0, 0));
        assert!(!rt.capture.failed);
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}
