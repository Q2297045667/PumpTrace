use super::*;

impl Journal {
    pub(crate) fn repairable(&self, id: &str) -> Result<Option<Hold>> {
        let Some(mut decision) = self.decisions(&[id], false)?.pop() else {
            return Ok(None);
        };
        let Some(hold) = decision.owners.remove(id) else {
            bail!("wrong transfer owner")
        };
        if hold.rescue.is_some()
            || decision.owners.len() != decision.settled.len()
            || !hold.single().is_some_and(|d| hold.desired(d).is_some())
            || self.0.query_row(
                "SELECT EXISTS(SELECT 1 FROM transfer_repairs WHERE token=? AND participant=?)",
                params![hold.token, id],
                |r| r.get(0),
            )?
        {
            return Ok(None);
        }
        Ok(Some(hold))
    }

    // Spend authority before touching the live inventory. If the COMMIT
    // response is lost a subsequent attempt cannot grant the same items.
    pub(crate) fn claim_repair(&self, id: &str, hold: &Hold, time: i64) -> Result<()> {
        let tx = self.0.transaction()?;
        let decision = self
            .decisions(&[id], true)?
            .pop()
            .context("no pending transfer")?;
        ensure!(
            decision.owners.get(id) == Some(hold) && !decision.settled.contains(id),
            "transfer changed during repair"
        );
        ensure!(
            hold.rescue.is_none()
                && decision.settled.len() + 1 == decision.owners.len()
                && hold.single().is_some_and(|d| hold.desired(d).is_some()),
            "transfer not eligible for manual repair"
        );
        tx.execute(
            "INSERT INTO transfer_repairs(token,participant,edit,claimed_at,witness) VALUES(?,?,?,?,?)",
            params![hold.token, id, hold.edit, time,hold.token],
        )?;
        tx.commit()
    }

    // Check before minting any replacement receipt. Only a new preflight
    // proving a different interrupted save may authorize another one.
    pub(crate) fn spent_rescues(&self, owners: &[(&str, &Hold)]) -> Result<HashSet<String>> {
        if owners.is_empty() {
            return Ok(HashSet::new());
        }
        let tokens = owners
            .iter()
            .map(|(_, h)| Value::Text(h.token.clone()))
            .collect::<Vec<_>>();
        let mut spent = HashSet::new();
        for row in self.0.query(
            &format!(
                "SELECT token,participant,witness FROM transfer_repairs WHERE token IN ({})",
                placeholders(tokens.len())
            ),
            &tokens,
        )? {
            let (token, id, witness) = (row.text(0)?, row.text(1)?, row.text(2)?);
            if owners.iter().any(|(owner, h)| {
                *owner == id && h.token == token && h.witness.as_deref() == Some(witness)
            }) {
                spent.insert(id.to_owned());
            }
        }
        Ok(spent)
    }

    // Record authorization only after the temporary receipts are durable.
    pub(crate) fn claim_rescues(
        &self,
        owners: &[(&str, &Hold)],
        time: i64,
    ) -> Result<HashSet<String>> {
        let ids = owners.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        let tx = self.0.transaction()?;
        let groups = self.decisions(&ids, true)?;
        let spent = self.spent_rescues(owners)?;
        let mut granted = HashSet::new();
        let mut insert =
            Insert::new("INSERT INTO transfer_repairs(token,participant,edit,claimed_at,witness)");
        for group in groups {
            for (id, hold) in group.owners {
                if group.settled.contains(&id)
                    || hold.rescue.is_none()
                    || !owners.iter().any(|(who, h)| *who == id && *h == &hold)
                    || spent.contains(&id)
                {
                    continue;
                }
                let witness = hold.witness.context("missing truncation witness")?;
                insert.push(database::values![hold.token, id, hold.edit, time, witness]);
                granted.insert(id);
            }
        }
        insert.flush(&tx)?;
        tx.commit()?;
        Ok(granted)
    }

    #[cfg(test)]
    pub(crate) fn settle_hold(&self, id: &str, hold: &Hold) -> Result<()> {
        self.settle_holds(&[(id, hold)])
    }

    pub(crate) fn settle_holds(&self, ready: &[(&str, &Hold)]) -> Result<()> {
        let ids = ready.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        let tx = self.0.transaction()?;
        let decisions = self.decisions(&ids, true)?;
        let mut verified = HashSet::new();
        let mut confirmed = Vec::new();
        let mut cancelled = Vec::new();
        let mut batches = Vec::new();
        for decision in decisions {
            let mut complete = true;
            for (id, hold) in &decision.owners {
                if decision.settled.contains(id) {
                    continue;
                }
                if let Some((_, requested)) = ready.iter().find(|(who, _)| *who == id) {
                    ensure!(*requested == hold, "transfer changed during recovery");
                    verified.insert(id.clone());
                } else {
                    complete = false;
                }
            }
            if complete {
                let first = decision
                    .owners
                    .values()
                    .next()
                    .context("no transfer owners")?;
                if let Some(batch) = first.batch {
                    let results = decision
                        .members
                        .iter()
                        .map(|id| (*id, first.delivering))
                        .collect::<Vec<_>>();
                    batches.push((batch, decision.source, results));
                } else if first.delivering {
                    confirmed.push(first.edit)
                } else {
                    cancelled.push(first.edit)
                }
            }
        }
        ensure!(
            verified.len() == ready.len(),
            "missing or duplicate transfer owner"
        );
        let args = ids
            .iter()
            .map(|id| Value::Text((*id).into()))
            .collect::<Vec<_>>();
        ensure!(
            tx.execute(
                &format!(
                    "UPDATE transfer_holds SET settled=1 WHERE settled=0 AND participant IN ({})",
                    placeholders(ids.len())
                ),
                &args
            )? == ids.len(),
            "settlement changed"
        );
        if !confirmed.is_empty() {
            confirm(&tx, &confirmed, true)?;
        }
        if !cancelled.is_empty() {
            cancel(&tx, &cancelled)?;
        }
        for (batch, source, results) in batches {
            Self::finish_batch(&tx, batch, source, &results, true)?;
        }
        self.invalidate_reports();
        tx.commit()
    }
}

fn cancel(tx: &Transaction<'_>, ids: &[i64]) -> Result<()> {
    let args = ids_arg(ids)?;
    let list = placeholders(ids.len());
    let removed=tx.execute(&format!(
        "DELETE FROM transfer_holds WHERE batch IS NULL AND delivering=0 AND settled=1 AND edit IN ({list})"
    ),&args)?;
    let resources = tx.execute(
        &format!("DELETE FROM resource_hits WHERE edit IN ({list})"),
        &args,
    )?;
    let slots = tx.execute(
        &format!("DELETE FROM item_slots WHERE edit IN ({list})"),
        &args,
    )?;
    let edits = tx.execute(
        &format!(
            "UPDATE edits SET unconfirmed=0,action='manage',detail='cancelled item transfer'
         WHERE unconfirmed=1 AND id IN ({list})"
        ),
        &args,
    )?;
    ensure!(
        removed == 2 * ids.len()
            && slots == removed
            && resources == ids.len()
            && edits == ids.len(),
        "incomplete transfer cancellation"
    );
    Ok(())
}
