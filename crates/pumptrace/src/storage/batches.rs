use super::*;

enum Reservation<'a> {
    Plain,
    Wait(&'a str),
    Replay(&'a str),
}

impl Journal {
    pub(crate) fn begin_replay(
        &self,
        now: i64,
        operator: &str,
        uuid: &str,
        source: Option<i64>,
        ids: &[i64],
        token: &str,
    ) -> Result<i64> {
        self.begin_batch(
            now,
            operator,
            uuid,
            source,
            ids.iter().copied(),
            Reservation::Replay(token),
        )
    }

    /// Persist intent first. Interrupted batches remain visible and block further edits at those positions.
    pub fn begin(
        &mut self,
        now: i64,
        operator: &str,
        uuid: &str,
        source: Option<i64>,
        ids: impl Iterator<Item = i64>,
    ) -> Result<i64> {
        self.begin_batch(now, operator, uuid, source, ids, Reservation::Plain)
    }

    pub fn enqueue(
        &mut self,
        now: i64,
        operator: &str,
        operator_uuid: &str,
        source: Option<i64>,
        ids: impl Iterator<Item = i64>,
        uuid: &str,
    ) -> Result<i64> {
        self.begin_batch(
            now,
            operator,
            operator_uuid,
            source,
            ids,
            Reservation::Wait(uuid),
        )
    }

    fn begin_batch(
        &self,
        now: i64,
        operator: &str,
        operator_uuid: &str,
        source: Option<i64>,
        ids: impl Iterator<Item = i64>,
        reservation: Reservation<'_>,
    ) -> Result<i64> {
        let tx = self.0.transaction()?;
        let batch = tx.reserve("batches", 1)?;
        tx.execute(
            "INSERT INTO batches(id,time,operator,operator_uuid,source) VALUES (?,?,?,?,?)",
            params![batch, now, operator, operator_uuid, source],
        )?;
        let mut members = Insert::new("INSERT INTO members(batch,edit)");
        let mut count = 0;
        for id in ids {
            count += 1;
            ensure!(count <= MAX_BATCH, "oversized batch");
            members.push(database::values![batch, id]);
        }
        ensure!(count > 0, "empty batch");
        members.flush(&tx)?;
        if let Reservation::Replay(token) = reservation {
            self.reserve_replay(&tx, batch, token)?;
        } else if let Reservation::Wait(uuid) = reservation {
            ensure!(
                !self.offline_pending(uuid)?,
                "inventory change already queued"
            );
            tx.execute(
                "INSERT INTO queued(batch,uuid) VALUES (?,?)",
                params![batch, uuid],
            )?;
        }
        tx.commit()?;
        Ok(batch)
    }

    pub fn finish(
        &mut self,
        batch: i64,
        source: Option<i64>,
        results: &[(i64, bool)],
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        Self::finish_batch(&tx, batch, source, results, false)?;
        tx.commit()
    }

    pub(super) fn finish_batch(
        tx: &database::Transaction<'_>,
        batch: i64,
        source: Option<i64>,
        results: &[(i64, bool)],
        settled: bool,
    ) -> Result<()> {
        // A replay batch owns one decision, including shared players and
        // slots touched by multiple members. Never finish a subset.
        let rows = tx.query(
            "SELECT delivering FROM transfer_holds WHERE batch=?",
            params![batch],
        )?;
        if !rows.is_empty() {
            let done = rows[0].get::<bool>(0)?;
            ensure!(
                rows.len() >= 2
                    && results.iter().all(|r| r.1 == done)
                    && tx.query_row(
                        "SELECT COUNT(*) FROM members WHERE batch=?",
                        params![batch],
                        |r| r.get::<i64>(0)
                    )? == i64::try_from(results.len())?
                    && tx.execute(
                        "DELETE FROM transfer_holds WHERE batch=? AND delivering=? AND settled=?",
                        params![batch, done, settled]
                    )? == rows.len(),
                "incomplete replay decision"
            );
        }
        for done in [false, true] {
            let ids = results
                .iter()
                .filter(|r| r.1 == done)
                .map(|r| Value::from(r.0))
                .collect::<Vec<_>>();
            if ids.is_empty() {
                continue;
            }
            let list = placeholders(ids.len());
            let mut args = vec![Value::Int(i64::from(done)), batch.into()];
            args.extend_from_slice(&ids);
            let update = format!(
                "UPDATE members SET done=? WHERE batch=? AND done IS NULL AND edit IN ({list})"
            );
            ensure!(
                tx.execute(&update, &args)? == ids.len(),
                "unknown or completed entry"
            );
            if done {
                args.clear();
                let predicate = if let Some(source) = source {
                    args.push(source.into());
                    "SET rolled_by=NULL WHERE rolled_by=?"
                } else {
                    args.push(batch.into());
                    "SET rolled_by=? WHERE rolled_by IS NULL"
                };
                args.extend_from_slice(&ids);
                ensure!(
                    tx.execute(
                        &format!("UPDATE edits {predicate} AND id IN ({list})"),
                        &args
                    )? == ids.len(),
                    "edit changed during batch"
                );
            }
        }
        Ok(())
    }

    pub fn waiting(&self, uuid: &str) -> Result<Option<i64>> {
        self.0.optional(
            "SELECT batch FROM queued WHERE uuid=?",
            params![uuid],
            |r| r.get(0),
        )
    }

    pub fn queued(&self, batch: i64) -> Result<Option<String>> {
        self.0.optional(
            "SELECT uuid FROM queued WHERE batch=?",
            params![batch],
            |r| r.get(0),
        )
    }

    /// Read the confirmed set, never repeat the original time or radius query on login.
    pub fn queued_edits(&self, batch: i64) -> Result<(Option<i64>, Vec<Edit>)> {
        let source = self.0.query_row(
            "SELECT source FROM batches WHERE id=?",
            params![batch],
            |r| r.get(0),
        )?;
        let sql = format!(
            "{SELECT_EDITS} WHERE id IN (SELECT edit FROM members WHERE batch=? AND done IS NULL)
             ORDER BY id DESC LIMIT ?"
        );
        let edits = self.read_edits(
            self.0
                .query(&sql, params![batch, i64::try_from(MAX_BATCH)? + 1])?,
        )?;
        ensure!(
            (1..=MAX_BATCH).contains(&edits.len()),
            "invalid queued batch"
        );
        Ok((source, edits))
    }

    /// Commit this before any world write. A crash afterward must leave a manual review,
    /// never an automatically retried transfer.
    pub fn claim(&mut self, batch: i64, uuid: &str) -> Result<bool> {
        Ok(self.0.execute(
            "DELETE FROM queued WHERE batch=? AND uuid=?",
            params![batch, uuid],
        )? == 1)
    }

    pub fn cancel_queue(&mut self, batch: i64) -> Result<bool> {
        let tx = self.0.transaction()?;
        let cancelled = tx.execute("DELETE FROM queued WHERE batch=?", params![batch])? == 1;
        if cancelled {
            tx.execute(
                "UPDATE members SET done=0 WHERE batch=? AND done IS NULL",
                params![batch],
            )?;
        }
        tx.commit()?;
        Ok(cancelled)
    }
}
