use super::*;
use crate::storage::tests::{place, transfer};

const A: &str = "11111111-1111-4111-8111-111111111111";
const B: &str = "22222222-2222-4222-8222-222222222222";
const C: &str = "33333333-3333-4333-8333-333333333333";
const D: &str = "44444444-4444-4444-8444-444444444444";
const ONE: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const TWO: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

fn movement(from: &str, to: &str) -> Result<Edit> {
    transfer(
        &place("Alex", [1, 2, 3]).loc,
        &Store::Player(from.into()),
        &Store::Ender(to.into()),
    )
}

fn pending(db: &Journal, owner: &str) -> Result<Hold> {
    db.held(owner)?.context("missing transfer hold")
}

#[test]
fn recover_transfers_and_replay_in_both_directions() -> Result<()> {
    let mut db = Journal::open(Path::new(":memory:"))?;
    exercise(&mut db)
}

pub(in crate::storage) fn exercise(db: &mut Journal) -> Result<()> {
    let id = db.stage_transfers(
        &[movement(A, B)?, movement(C, D)?],
        &[ONE.into(), TWO.into()],
    )?;
    let second = id + 1;
    assert!(
        db.stage_transfers(&[movement(A, D)?], &[TWO.into()])
            .is_err()
    );
    assert!(db.confirm_inventory(id).is_err());
    assert!(db.confirm_transfers(&[id, second]).is_err());
    assert!(db.commit_transfers(&[id, second + 1]).is_err());
    let stale = pending(db, A)?;
    assert!(!stale.delivering);
    db.commit_transfers(&[id])?;
    assert!(db.settle_hold(A, &stale).is_err());
    let credit = pending(db, B)?;
    assert!(credit.delivering && credit.deltas[0].before.is_none());
    db.settle_hold(B, &credit)?;
    assert!(db.held(B)?.is_none());
    let stores = [
        Store::Player(B.into()),
        Store::Ender(A.into()),
        Store::Player("free".into()),
    ];
    assert_eq!(
        db.transfer_conflicts(stores.iter())?,
        HashSet::from([A.into(), B.into()])
    );
    assert!(db.settle_hold(B, &credit).is_err());
    assert!(db.confirm_transfers(&[id]).is_err());
    db.settle_hold(C, &pending(db, C)?)?;
    assert!(db.commit_transfers(&[second]).is_err());
    assert_eq!(
        db.held_players()?,
        HashSet::from([A.to_owned(), D.to_owned()])
    );
    db.settle_hold(A, &pending(db, A)?)?;
    db.settle_hold(D, &pending(db, D)?)?;
    assert!(db.held_players()?.is_empty());
    assert_eq!(
        db.0.query_row(
            "SELECT action FROM edits WHERE id=?",
            params![second],
            |r| r.get::<String>(0)
        )?,
        "manage"
    );
    for table in ["resource_hits", "item_slots"] {
        assert!(
            db.0.query(
                &format!("SELECT edit FROM {table} WHERE edit=?"),
                params![second]
            )?
            .is_empty()
        );
    }

    let rollback = db.begin_replay(101, "Op", "op", None, &[id], ONE)?;
    assert!(db.finish(rollback, None, &[(id, true)]).is_err());
    assert!(pending(db, A)?.deltas[0].before.is_none());
    db.decide_replay(rollback, 2)?;
    assert!(db.confirm_transfers(&[id]).is_err());
    db.settle_hold(A, &pending(db, A)?)?;
    db.settle_hold(B, &pending(db, B)?)?;
    assert_eq!(db.recent(1)?[0].done, 1);
    let restore = db.begin_replay(102, "Op", "op", Some(rollback), &[id], TWO)?;
    assert_eq!(pending(db, A)?.batch, Some(restore));
    assert!(pending(db, A)?.deltas[0].after.is_none());
    db.settle_hold(B, &pending(db, B)?)?;
    db.settle_hold(A, &pending(db, A)?)?;
    assert_eq!(db.recent(1)?[0].skipped, 1);

    let retry = db.begin_replay(103, "Op", "op", Some(rollback), &[id], ONE)?;
    db.decide_replay(retry, 2)?;
    db.finish(retry, Some(rollback), &[(id, true)])?;
    assert!(db.held_players()?.is_empty());

    let group = db.stage_transfers(
        &[movement(A, B)?, movement(C, D)?],
        &[ONE.into(), TWO.into()],
    )?;
    db.commit_transfers(&[group, group + 1])?;
    db.confirm_transfers(&[group, group + 1])?;
    assert!(db.held_players()?.is_empty());
    interrupted_chain(db)?;
    rescue_claims(db)?;
    Ok(())
}

#[test]
fn malformed_pair_never_authorizes_recovery() -> Result<()> {
    let db = Journal::open(Path::new(":memory:"))?;
    assert!(
        db.stage_transfers(&[movement(A, A)?], &[ONE.into()])
            .is_err()
    );
    assert!(
        db.stage_transfers(
            &[movement(A, B)?, movement(C, D)?],
            &[ONE.into(), ONE.into()]
        )
        .is_err()
    );
    assert_eq!(db.stats()?.0, 0);
    let edit = db.stage_transfers(&[movement(A, B)?], &[ONE.into()])?;
    db.0.execute(
        "UPDATE item_slots SET slot=? WHERE edit=? AND store_kind='player'",
        params![i64::try_from(items::CURSOR)?, edit],
    )?;
    assert!(db.held(B).is_err());
    db.0.execute(
        "UPDATE item_slots SET slot=1,before_data=? WHERE edit=? AND store_kind='player'",
        params![r#"{"name":"minecraft:apple","count":4}"#, edit],
    )?;
    assert!(db.held(A).is_err());
    Ok(())
}

#[test]
fn lost_receipt_can_only_be_claimed_once_after_partner_settlement() -> Result<()> {
    let db = Journal::open(Path::new(":memory:"))?;
    let id = db.stage_transfers(&[movement(A, B)?], &[ONE.into()])?;
    db.commit_transfers(&[id])?;
    let hold = pending(&db, B)?;
    assert!(db.repairable(B)?.is_none());
    assert!(db.claim_repair(B, &hold, 2).is_err());
    db.settle_hold(A, &pending(&db, A)?)?;
    assert!(db.repairable(B)?.is_some());
    let mut wrong = hold.clone();
    wrong.token = TWO.into();
    assert!(db.claim_repair(B, &wrong, 2).is_err());
    db.claim_repair(B, &hold, 2)?;
    assert!(db.repairable(B)?.is_none());
    assert!(db.claim_repair(B, &hold, 3).is_err());
    db.settle_hold(B, &hold)?;
    assert!(db.repairable(B)?.is_none());
    Ok(())
}

fn interrupted_chain(db: &mut Journal) -> Result<()> {
    let mut later = transfer(
        &place("Alex", [1, 2, 3]).loc,
        &Store::Ender(B.into()),
        &Store::Player(C.into()),
    )?;
    if let Change::Items(d) = &mut later.change {
        d[0].slot = 0;
    }
    let first = db.stage_transfers(&[movement(A, B)?], &[ONE.into()])?;
    db.commit_transfers(&[first])?;
    db.confirm_transfers(&[first])?;
    let last = db.stage_transfers(&[later], &[TWO.into()])?;
    db.commit_transfers(&[last])?;
    db.confirm_transfers(&[last])?;
    let ids = [last, first];
    let batch = db.begin_replay(201, "Op", "op", None, &ids, ONE)?;
    assert!(db.decide_replay(batch, 2).is_err());
    assert!(db.finish(batch, None, &[(first, false)]).is_err());
    db.decide_replay(batch, 3)?;
    assert!(
        db.finish(batch, None, &[(first, true), (last, false)])
            .is_err()
    );
    let owners = db.held_many(&[A, B, C])?;
    let middle = &owners[B].deltas[0];
    assert!(middle.before.is_none() && middle.after.is_none());
    assert!(owners[A].deltas[0].after.is_some() && owners[C].deltas[0].after.is_none());
    db.settle_holds(&[(A, &owners[A]), (B, &owners[B])])?;
    assert_eq!(db.held_players()?, HashSet::from([C.to_owned()]));
    assert_eq!(db.recent(1)?[0].done, 0);
    db.settle_hold(C, &owners[C])?;
    assert_eq!(db.recent(1)?[0].done, 2);
    let restore = db.begin_replay(202, "Op", "op", Some(batch), &ids, TWO)?;
    db.decide_replay(restore, 3)?;
    let owners = db.held_many(&[A, B, C])?;
    assert!(owners[A].deltas[0].before.is_some() && owners[C].deltas[0].after.is_some());
    db.settle_holds(&[(C, &owners[C]), (A, &owners[A]), (B, &owners[B])])?;
    assert_eq!(db.recent(1)?[0].done, 2);
    assert!(db.held_players()?.is_empty());
    Ok(())
}

fn rescue_claims(db: &mut Journal) -> Result<()> {
    let first = db.stage_transfers(
        &[movement(A, B)?, movement(C, D)?],
        &[ONE.into(), TWO.into()],
    )?;
    db.commit_transfers(&[first, first + 1])?;
    let stale = pending(db, B)?;
    assert!(db.claim_rescues(&[(B, &stale)], 211)?.is_empty());
    let proof = [
        (B, ONE, true, "backup B".into()),
        (D, TWO, true, "backup D".into()),
    ];
    assert_eq!(
        db.attach_rescues(
            C,
            &[
                (B, TWO, true, "other".into()),
                (D, TWO, false, "wrong phase".into())
            ]
        )?,
        0
    );
    assert_eq!(db.attach_rescues(C, &proof)?, 2);
    assert_eq!(db.attach_rescues(C, &proof)?, 0);
    let rows = db.held_many(&[A, B, C, D])?;
    assert!(db.claim_rescues(&[(B, &stale)], 212)?.is_empty());
    assert_eq!(
        db.claim_rescues(&[(B, &rows[B])], 213)?,
        HashSet::from([B.into()])
    );
    assert_eq!(
        db.claim_rescues(&[(D, &rows[D]), (B, &rows[B])], 214)?,
        HashSet::from([D.into()])
    );
    assert!(
        db.claim_rescues(&[(D, &rows[D]), (B, &rows[B])], 215)?
            .is_empty()
    );
    let previous = &rows[B];
    assert!(db.spent_rescues(&[(B, previous)])?.contains(B));
    // A second interrupted save must not let an old witness spend the new grant.
    assert_eq!(db.attach_rescues(A, &proof[..1])?, 1);
    assert_eq!(db.attach_rescues(C, &proof)?, 0);
    let latest = pending(db, B)?;
    assert_eq!(latest.witness.as_deref(), Some(A));
    assert!(db.spent_rescues(&[(B, &latest)])?.is_empty());
    assert!(db.claim_rescues(&[(B, previous)], 216)?.is_empty());
    assert_eq!(
        db.claim_rescues(&[(B, &latest)], 217)?,
        HashSet::from([B.into()])
    );
    assert!(db.settle_holds(&[(B, previous)]).is_err());
    db.settle_holds(&[(B, &latest), (A, &rows[A]), (D, &rows[D]), (C, &rows[C])])?;
    assert_eq!(db.attach_rescues(D, &proof)?, 0);
    assert!(db.held_players()?.is_empty());
    Ok(())
}
