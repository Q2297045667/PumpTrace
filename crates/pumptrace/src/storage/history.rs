use super::*;

// The first four arguments always identify the block, the fifth is our own batch.
const PENDING_BLOCK: &str = "EXISTS(SELECT 1 FROM members m JOIN edits e ON e.id=m.edit
    WHERE m.done IS NULL AND e.world=?1 AND e.x=?2 AND e.y=?3 AND e.z=?4
    AND m.batch<>?5 AND e.before_state IS NOT NULL)";

impl Journal {
    #[cfg(test)]
    pub fn slot_current(
        &self,
        store: &Store,
        slot: usize,
        ids: &[i64],
        source: Option<i64>,
        batch: Option<i64>,
    ) -> Result<bool> {
        self.slots_current(&[(store, slot, ids)], source, batch)
    }

    /// Match every slot suffix in bounded groups. An identical stack cannot
    /// justify crossing another edit. Replay snapshots and replaces entire
    /// stores, so an unsettled write on any of their slots must block it.
    pub fn slots_current(
        &self,
        slots: &[(&Store, usize, &[i64])],
        source: Option<i64>,
        batch: Option<i64>,
    ) -> Result<bool> {
        let mut containers = HashMap::<&Location, i64>::new();
        for group in slots.chunks(128) {
            let mut expected = HashMap::new();
            let mut args = Vec::with_capacity(group.len() * 3 + 3);
            let mut count = 0usize;
            for &(store, slot, ids) in group {
                let Some(&oldest) = ids.last() else {
                    return Ok(false);
                };
                let owner = serde_json::to_string(store)?;
                let slot = i64::try_from(slot)?;
                args.extend([owner.clone().into(), slot.into(), oldest.into()]);
                count += ids.len();
                expected.insert((owner, slot), ids.iter());
                if let Store::Container(loc, _) = store {
                    containers
                        .entry(loc)
                        .and_modify(|v| *v = (*v).min(oldest))
                        .or_insert(oldest);
                }
            }
            let keys = std::iter::repeat_n("(s.owner=? AND s.slot=? AND s.edit>=?)", group.len())
                .collect::<Vec<_>>()
                .join(" OR ");
            args.push(source.map_or(Value::Null, Value::from));
            args.push(batch.unwrap_or(-1).into());
            args.push(i64::try_from(count + 1)?.into());
            let rows=self.0.query(&format!(
                "SELECT s.owner,s.slot,s.edit,e.rolled_by FROM item_slots s JOIN edits e ON e.id=s.edit
                WHERE ({keys}) AND (e.rolled_by IS NULL OR e.rolled_by=?)
                AND NOT EXISTS (SELECT 1 FROM members m JOIN item_slots p ON p.edit=m.edit
                    WHERE m.done IS NULL AND m.batch<>? AND p.owner=s.owner)
                AND NOT EXISTS (SELECT 1 FROM edits u JOIN item_slots p ON p.edit=u.id
                    WHERE u.unconfirmed=1 AND p.owner=s.owner)
                ORDER BY s.edit DESC LIMIT ?"),&args)?;
            if rows.len() != count {
                return Ok(false);
            }
            for row in rows {
                let key = (row.get(0)?, row.get(1)?);
                if expected.get_mut(&key).and_then(Iterator::next).copied() != Some(row.get(2)?)
                    || row.get::<Option<i64>>(3)? != source
                {
                    return Ok(false);
                }
            }
        }
        // A replaced container can have the same type and contents but a different owner.
        for (loc, oldest) in containers {
            let [x, y, z] = loc.xyz;
            let sql = format!(
                "SELECT {PENDING_BLOCK} OR EXISTS(
                SELECT 1 FROM edits WHERE world=?1 AND x=?2 AND y=?3 AND z=?4
                AND id>?6 AND before_state IS NOT NULL)"
            );
            if self.0.query_row(
                &sql,
                params![loc.world, x, y, z, batch.unwrap_or(-1), oldest],
                |r| r.get(0),
            )? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // The participant key is shared by backpack and ender chest. A settled
    // half still owns its key until its partner has also been reconciled.
    pub(crate) fn transfer_conflicts<'a>(
        &self,
        stores: impl Iterator<Item = &'a Store>,
    ) -> Result<std::collections::HashSet<String>> {
        let mut owners = HashMap::new();
        for store in stores {
            let (Store::Player(id) | Store::Ender(id)) = store else {
                anyhow::bail!("expected personal store")
            };
            owners.insert(serde_json::to_string(store)?, id);
        }
        ensure!(
            !owners.is_empty() && owners.len() <= MAX_BATCH,
            "invalid transfer size"
        );
        let list = placeholders(owners.len());
        let args: Vec<Value> = owners
            .keys()
            .chain(owners.keys())
            .chain(owners.values().copied())
            .cloned()
            .map(Value::from)
            .collect();
        let rows = self.0.query(
            &format!(
                "SELECT s.owner FROM members m JOIN item_slots s ON s.edit=m.edit
             WHERE m.done IS NULL AND s.owner IN ({list})
             UNION SELECT s.owner FROM edits e JOIN item_slots s ON s.edit=e.id
             WHERE e.unconfirmed=1 AND s.owner IN ({list})
             UNION SELECT participant FROM transfer_holds WHERE participant IN ({list})"
            ),
            &args,
        )?;
        rows.into_iter()
            .map(|row| {
                let value = row.text(0)?;
                Ok(owners.get(value).map_or(value, |id| id.as_str()).to_owned())
            })
            .collect()
    }

    pub fn pending_store(&self, store: &Store) -> Result<bool> {
        self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM members m JOIN item_slots s ON s.edit=m.edit
            WHERE m.done IS NULL AND s.owner=?1)
            OR EXISTS(SELECT 1 FROM edits e JOIN item_slots s ON s.edit=e.id
            WHERE e.unconfirmed=1 AND s.owner=?1)",
            params![serde_json::to_string(store)?],
            |r| r.get(0),
        )
    }

    /// Only undo an uninterrupted suffix. Even a later edit with the same block state wins.
    pub fn current(
        &self,
        loc: &Location,
        ids: &[i64],
        source: Option<i64>,
        own_batch: Option<i64>,
    ) -> Result<bool> {
        let [x, y, z] = loc.xyz;
        if ids.is_empty() {
            return Ok(false);
        }
        let sql = format!(
            "SELECT id,rolled_by FROM edits WHERE world=?1 AND x=?2 AND y=?3 AND z=?4
            AND NOT {PENDING_BLOCK} AND before_state IS NOT NULL
            AND (rolled_by IS NULL OR rolled_by=?6) ORDER BY id DESC LIMIT ?7"
        );
        let mut rows = self
            .0
            .query(
                &sql,
                params![
                    loc.world,
                    x,
                    y,
                    z,
                    own_batch.unwrap_or(-1),
                    source,
                    i64::try_from(ids.len())?
                ],
            )?
            .into_iter();
        for id in ids {
            let Some(row) = rows.next() else {
                return Ok(false);
            };
            if row.get::<i64>(0)? != *id || row.get::<Option<i64>>(1)? != source {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
