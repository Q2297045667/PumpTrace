//! Each direct transfer or replay batch has one decision shared by all owners.
mod load;
mod settlement;
use super::*;
use crate::items;
use anyhow::{Context, bail};
use database::Transaction;
use std::collections::{BTreeMap, HashSet};

#[cfg(test)]
pub(super) mod tests;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Hold {
    pub edit: i64,
    pub token: String,
    pub delivering: bool,
    pub batch: Option<i64>,
    pub deltas: Vec<Delta>,
    pub rescue: Option<String>,
    pub witness: Option<String>,
}

impl Hold {
    pub(crate) fn desired<'a>(&self, d: &'a Delta) -> &'a Option<Stack> {
        if self.delivering { &d.after } else { &d.before }
    }

    pub(crate) fn single(&self) -> Option<&Delta> {
        match self.deltas.as_slice() {
            [d] if d.before != d.after => Some(d),
            _ => None,
        }
    }
}

pub(crate) const MAX_OWNERS: usize = 64;

fn uuid(value: &str) -> Result<&str> {
    ensure!(
        crate::filter::is_uuid(value) && !value.bytes().any(|b| b.is_ascii_uppercase()),
        "invalid transfer UUID"
    );
    Ok(value)
}

fn participant(delta: &Delta) -> Result<&str> {
    match &delta.store {
        Store::Player(id) if delta.slot < items::CURSOR => uuid(id),
        Store::Ender(id) if delta.slot < 256 => uuid(id),
        _ => bail!("invalid transfer endpoint"),
    }
}

pub(crate) fn participants(edit: &Edit) -> Result<[&str; 2]> {
    let Change::Items(deltas) = &edit.change else {
        bail!("expected item transfer")
    };
    ensure!(
        matches!(edit.action, Action::Inventory | Action::Container)
            && deltas.len() == 2
            && !items::changes_totals(deltas.iter()),
        "unbalanced transfer"
    );
    for d in deltas {
        ensure!(
            d.ground_xyz.is_none()
                && d.before != d.after
                && d.before
                    .iter()
                    .chain(&d.after)
                    .all(|s| s.count > 0 && !s.name.is_empty() && !s.is_receipt())
                && d.before
                    .as_ref()
                    .zip(d.after.as_ref())
                    .is_none_or(|(a, b)| a.same_item(b)),
            "invalid transfer stacks"
        );
    }
    let mut pair = [participant(&deltas[0])?, participant(&deltas[1])?];
    pair.sort_unstable();
    ensure!(pair[0] != pair[1], "duplicate transfer participant");
    Ok(pair)
}

const INSERT: &str = "INSERT INTO transfer_holds(participant,edit,token,side,batch)";

fn add_owners<'a>(
    insert: &mut Insert<'_>,
    id: i64,
    token: &str,
    batch: Option<i64>,
    owners: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    uuid(token)?;
    for (side, owner) in owners.into_iter().enumerate() {
        ensure!(side < MAX_OWNERS, "too many transfer owners");
        insert.push(database::values![
            owner,
            id,
            token,
            i64::try_from(side)?,
            batch
        ]);
    }
    Ok(())
}

pub(super) fn reserve(
    tx: &Transaction<'_>,
    first: i64,
    edits: &[Edit],
    tokens: &[String],
) -> Result<()> {
    let mut holds = Insert::new(INSERT);
    for (i, (edit, token)) in edits.iter().zip(tokens).enumerate() {
        add_owners(
            &mut holds,
            first + i64::try_from(i)?,
            token,
            None,
            participants(edit)?,
        )?;
        if holds.full() {
            holds.flush(tx)?;
        }
    }
    holds.flush(tx)
}

fn ids_arg(ids: &[i64]) -> Result<Vec<Value>> {
    ensure!(
        (1..=MAX_BATCH).contains(&ids.len()),
        "invalid transfer count"
    );
    Ok(ids.iter().copied().map(Value::Int).collect())
}

fn confirm(tx: &Transaction<'_>, ids: &[i64], settled: bool) -> Result<()> {
    let args = ids_arg(ids)?;
    let list = placeholders(ids.len());
    let mut held = vec![Value::Int(i64::from(settled))];
    held.extend_from_slice(&args);
    ensure!(
        tx.execute(
            &format!(
                "DELETE FROM transfer_holds WHERE batch IS NULL AND delivering=1
             AND settled=? AND edit IN ({list})"
            ),
            &held
        )? == 2 * ids.len(),
        "transfer is not ready for confirmation"
    );
    ensure!(
        tx.execute(
            &format!("UPDATE edits SET unconfirmed=0 WHERE unconfirmed=1 AND id IN ({list})"),
            &args
        )? == ids.len(),
        "missing staged transfer"
    );
    // A two-slot transfer conserves a single material, hence one hit per edit.
    ensure!(
        tx.execute(
            &format!(
                "UPDATE resource_hits SET visibility=0 WHERE visibility=2 AND edit IN ({list})"
            ),
            &args
        )? == ids.len(),
        "missing staged material"
    );
    Ok(())
}

impl Journal {
    pub(crate) fn stage_transfers(&self, edits: &[Edit], tokens: &[String]) -> Result<i64> {
        ensure!(
            (1..=MAX_BATCH).contains(&edits.len()) && edits.len() == tokens.len(),
            "invalid transfer group"
        );
        self.insert_edits(edits, &[], true, tokens)
    }

    pub(super) fn reserve_replay(
        &self,
        tx: &Transaction<'_>,
        batch: i64,
        token: &str,
    ) -> Result<()> {
        let (source, ids) = self.replay_members(batch)?;
        let mut entries = self.transfer_entries(&ids, false)?;
        let edits = ids
            .iter()
            .map(|id| entries.remove(id).context("missing replay member"))
            .collect::<Result<Vec<_>>>()?;
        let slots = load::replay_slots(edits, source)?;
        let mut holds = Insert::new(INSERT);
        add_owners(
            &mut holds,
            ids[0],
            token,
            Some(batch),
            slots.keys().map(String::as_str),
        )?;
        holds.flush(tx)
    }

    pub(crate) fn decide_replay(&self, batch: i64, count: usize) -> Result<()> {
        ensure!(
            (2..=MAX_OWNERS).contains(&count),
            "invalid replay owner count"
        );
        let tx = self.0.transaction()?;
        let rows = tx.execute(
            "UPDATE transfer_holds SET delivering=1 WHERE batch=? AND delivering=0 AND settled=0",
            params![batch],
        )?;
        ensure!(rows == count, "replay decision changed");
        tx.commit()
    }

    pub(crate) fn commit_transfers(&self, ids: &[i64]) -> Result<()> {
        let args = ids_arg(ids)?;
        let tx = self.0.transaction()?;
        ensure!(
            tx.execute(
                &format!(
                    "UPDATE transfer_holds SET delivering=1 WHERE delivering=0
                     AND settled=0 AND batch IS NULL AND edit IN ({})",
                    placeholders(ids.len())
                ),
                &args
            )? == 2 * ids.len(),
            "transfer decision changed"
        );
        tx.commit()
    }

    pub(crate) fn confirm_transfers(&self, ids: &[i64]) -> Result<()> {
        self.invalidate_reports();
        let tx = self.0.transaction()?;
        confirm(&tx, ids, false)?;
        tx.commit()
    }

    pub(crate) fn attach_rescues(
        &self,
        witness: &str,
        backups: &[(&str, &str, bool, String)],
    ) -> Result<usize> {
        let tx = self.0.transaction()?;
        uuid(witness)?;
        let mut attached = 0;
        for (id, token, delivering, data) in backups {
            attached += tx.execute(
                "UPDATE transfer_holds SET rescue=?,witness=? WHERE participant=? AND token=?
                 AND delivering=? AND settled=0 AND (witness IS NULL OR witness<>?)
                 AND NOT EXISTS(SELECT 1 FROM transfer_repairs WHERE token=? AND participant=? AND witness=?)",
                params![data,witness,id,token,delivering,witness,token,id,witness]
            )?;
        }
        tx.commit()?;
        Ok(attached)
    }

    pub(crate) fn held_players(&self) -> Result<HashSet<String>> {
        self.0
            .query(
                "SELECT participant FROM transfer_holds WHERE settled=0 LIMIT ?",
                params![i64::try_from(pumptrace_storage::MAX_ROWS)? + 1],
            )?
            .iter()
            .map(|row| Ok(uuid(row.text(0)?)?.to_owned()))
            .collect()
    }
}
