//! Load each decision once, even when both endpoints join in the same tick.
use super::*;
use crate::transfer::Transfer;

pub(super) struct Decision {
    pub owners: BTreeMap<String, Hold>,
    pub settled: HashSet<String>,
    pub members: Vec<i64>,
    pub source: Option<i64>,
}

type InventoryChanges = BTreeMap<String, Vec<Delta>>;

fn by_owner(deltas: impl IntoIterator<Item = Delta>) -> Result<InventoryChanges> {
    let mut slots = InventoryChanges::new();
    for d in deltas {
        slots.entry(participant(&d)?.into()).or_default().push(d);
    }
    ensure!(
        (2..=MAX_OWNERS).contains(&slots.len()),
        "invalid transfer owners"
    );
    Ok(slots)
}

pub(super) fn replay_slots(edits: Vec<Edit>, source: Option<i64>) -> Result<InventoryChanges> {
    for e in &edits {
        participants(e)?;
        ensure!(e.rolled_by == source, "transfer replay state changed");
    }
    let plan = Transfer::new(edits, source.is_some()).context("discontinuous transfer history")?;
    by_owner(plan.slots.into_values().map(|(d, _)| d))
}

impl Journal {
    pub(super) fn replay_members(&self, batch: i64) -> Result<(Option<i64>, Vec<i64>)> {
        let rows = self.0.query(
            "SELECT b.source,m.edit,m.done FROM batches b JOIN members m ON m.batch=b.id
             WHERE b.id=? AND NOT EXISTS (SELECT 1 FROM queued q WHERE q.batch=b.id)
             ORDER BY m.edit DESC LIMIT ?",
            params![batch, i64::try_from(MAX_BATCH + 1)?],
        )?;
        ensure!(
            (1..=MAX_BATCH).contains(&rows.len()),
            "invalid transfer member count"
        );
        let mut ids = Vec::with_capacity(rows.len());
        for row in &rows {
            ensure!(row.optional(2)?.is_none(), "replay already settled");
            ids.push(row.get(1)?);
        }
        Ok((rows[0].get(0)?, ids))
    }

    pub(super) fn transfer_entries(&self, ids: &[i64], staged: bool) -> Result<HashMap<i64, Edit>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut args = ids_arg(ids)?;
        args.push(Value::Int(i64::from(staged)));
        let rows = self.0.query(
            &format!(
                "{SELECT_EDITS} WHERE id IN ({}) AND unconfirmed=?",
                placeholders(ids.len())
            ),
            &args,
        )?;
        ensure!(rows.len() == ids.len(), "missing transfer edit");
        Ok(self
            .read_edits(rows)?
            .into_iter()
            .map(|e| (e.id, e))
            .collect())
    }

    pub(super) fn decisions(&self, ids: &[&str], lock: bool) -> Result<Vec<Decision>> {
        ensure!(
            (1..=MAX_OWNERS).contains(&ids.len()),
            "invalid recovery wave"
        );
        let mut sql=format!(
            "SELECT participant,edit,token,delivering,batch,settled,side,rescue,witness FROM transfer_holds
             WHERE token IN (SELECT token FROM transfer_holds WHERE participant IN ({}) AND settled=0)
             ORDER BY token,side",placeholders(ids.len()));
        if lock && matches!(self.0, Database::Remote(..)) {
            sql.push_str(" FOR UPDATE");
        }
        let args = ids
            .iter()
            .map(|id| Value::Text((*id).into()))
            .collect::<Vec<_>>();
        let mut grouped = BTreeMap::<String, Vec<Row>>::new();
        let mut direct = Vec::new();
        for row in self.0.query(&sql, &args)? {
            let group = grouped.entry(uuid(row.text(2)?)?.to_owned()).or_default();
            if group.is_empty() && row.optional(4)?.is_none() {
                direct.push(row.get(1)?);
            }
            group.push(row);
        }
        let mut entries = self.transfer_entries(&direct, true)?;
        let mut result = Vec::new();
        for (token, rows) in grouped {
            let edit = rows[0].get(1)?;
            let delivering = rows[0].get(3)?;
            let batch: Option<i64> = rows[0].get(4)?;
            let (source, members, slots) = if let Some(batch) = batch {
                let (source, members) = self.replay_members(batch)?;
                ensure!(members[0] == edit, "wrong replay anchor");
                let mut records = self.transfer_entries(&members, false)?;
                let edits = members
                    .iter()
                    .map(|id| records.remove(id).context("missing replay edit"))
                    .collect::<Result<Vec<_>>>()?;
                (source, members, replay_slots(edits, source)?)
            } else {
                let entry = entries.remove(&edit).context("missing direct transfer")?;
                participants(&entry)?;
                ensure!(entry.rolled_by.is_none(), "transfer already rolled back");
                let Change::Items(deltas) = entry.change else {
                    bail!("expected transfer")
                };
                (None, vec![edit], by_owner(deltas)?)
            };
            ensure!(slots.len() == rows.len(), "incomplete transfer");
            let mut owners = BTreeMap::new();
            let mut settled = HashSet::new();
            for (side, ((id, deltas), row)) in slots.into_iter().zip(rows).enumerate() {
                ensure!(
                    row.text(0)? == id
                        && row.get::<i64>(1)? == edit
                        && row.get::<bool>(3)? == delivering
                        && row.get::<Option<i64>>(4)? == batch
                        && row.get::<i64>(6)? == i64::try_from(side)?,
                    "inconsistent transfer participants"
                );
                if row.get::<bool>(5)? {
                    settled.insert(id.clone());
                }
                owners.insert(
                    id,
                    Hold {
                        edit,
                        token: token.clone(),
                        delivering,
                        batch,
                        deltas,
                        rescue: row.get(7)?,
                        witness: row.get(8)?,
                    },
                );
            }
            result.push(Decision {
                owners,
                settled,
                members,
                source,
            });
        }
        Ok(result)
    }

    pub(crate) fn held_many(&self, ids: &[&str]) -> Result<HashMap<String, Hold>> {
        let mut holds = HashMap::new();
        for group in self.decisions(ids, false)? {
            for (id, h) in group.owners {
                if !group.settled.contains(&id) && ids.contains(&id.as_str()) {
                    holds.insert(id, h);
                }
            }
        }
        Ok(holds)
    }

    #[cfg(test)]
    pub(crate) fn held(&self, id: &str) -> Result<Option<Hold>> {
        Ok(self.held_many(&[id])?.remove(id))
    }
}
