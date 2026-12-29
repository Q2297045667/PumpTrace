use super::*;

pub(super) const SLOT_COLUMNS: &str =
    "owner,slot,before_data,after_data,x,y,z,container,personal,before_item,after_item";
pub(super) type SlotRows = HashMap<i64, Vec<Row>>;

// The extra row signals pagination or an oversized preview.
pub(super) fn page(args: &mut Vec<Value>, page: i64, limit: usize) -> Result<()> {
    let limit = i64::try_from(limit)?;
    args.extend([(limit + 1).into(), ((page - 1) * limit).into()]);
    Ok(())
}

impl Journal {
    pub(crate) fn last_username(&self, id: &str) -> Result<Option<String>> {
        self.0.optional(
            "SELECT player FROM edits WHERE uuid=? AND action='session' ORDER BY id DESC LIMIT 1",
            params![id],
            |row| row.get(0),
        )
    }

    /// All filters bind values separately.
    pub fn select(
        &self,
        filter: &Filter,
        now: i64,
        limit: usize,
        rollback: bool,
        restore: Option<i64>,
    ) -> Result<Vec<Edit>> {
        let (sql, mut args) = if !rollback
            && restore.is_none()
            && let Some((ids, mut args)) = resources::lookup(filter, now, false)
        {
            let sql = format!(
                "{SELECT_EDITS} JOIN ({ids} ORDER BY edit DESC LIMIT ? OFFSET ?) page
                ON page.edit=edits.id WHERE edits.unconfirmed=0 ORDER BY edits.id DESC"
            );
            if self.0.postgres() {
                page(&mut args, filter.page, limit)?;
                let (rows, slots) = self.0.resource_page(&sql, &args)?;
                return Self::decode_edits(rows, slots);
            }
            (sql, args)
        } else {
            let (mut sql, args) = Self::selection(filter, now, rollback, restore)?;
            sql.push_str(" ORDER BY id DESC LIMIT ? OFFSET ?");
            (sql, args)
        };
        page(&mut args, filter.page, limit)?;
        self.read_edits(self.0.query(&sql, &args)?)
    }

    pub(super) fn read_edits(&self, rows: Vec<Row>) -> Result<Vec<Edit>> {
        let mut slots = HashMap::<i64, Vec<Row>>::new();
        let mut ids = Vec::with_capacity(rows.len());
        for row in &rows {
            if row.optional(12)?.is_none() || row.optional(9)?.is_some() {
                ids.push(Value::Int(row.get(0)?));
            }
        }
        if !ids.is_empty() {
            let sql = format!(
                "SELECT {SLOT_COLUMNS},edit
                 FROM item_slots WHERE edit IN ({}) ORDER BY edit,owner,slot",
                placeholders(ids.len())
            );
            for row in self.0.query(&sql, &ids)? {
                slots.entry(row.get(11)?).or_default().push(row);
            }
        }
        Self::decode_edits(rows, slots)
    }

    fn decode_edits(rows: Vec<Row>, mut slots: SlotRows) -> Result<Vec<Edit>> {
        let mut edits = Vec::with_capacity(rows.len());
        let mut bytes = 0;
        for row in rows {
            let id = row.get(0)?;
            let action =
                Action::parse(row.text(8)?).ok_or_else(|| anyhow::anyhow!("unknown action"))?;
            let xyz = [row.get(5)?, row.get(6)?, row.get(7)?];
            let loot_count: i64 = row.get(14)?;
            ensure!(
                loot_count == 0
                    || matches!(action, Action::Break | Action::Natural | Action::Explosion),
                "unexpected block loot"
            );
            let detail = row.optional(12)?;
            ensure!(
                detail.is_none_or(|s| s.len() <= 8192),
                "invalid audit detail"
            );
            let change = if action.read_only() {
                Change::Audit(row.text(12)?.to_owned())
            } else if action.items() {
                let deltas = slots::deltas(&mut slots, id, &mut bytes)?;
                ensure!(!deltas.is_empty(), "missing item transaction");
                Change::Items(deltas)
            } else {
                let before = row.text(9)?;
                let after = row.text(10)?;
                bytes += before.len() + after.len();
                ensure!(bytes <= MAX_QUERY_BYTES, "block query exceeds 8 MiB");
                let drops = slots::deltas(&mut slots, id, &mut bytes)?;
                let loot = match loot_count {
                    0 if drops.is_empty() => Loot::None,
                    -1 if drops.is_empty() => Loot::Unresolved,
                    _ => Loot::Linked(drops),
                };
                ensure!(
                    loot.checked_count(xyz)? == loot_count,
                    "block loot count mismatch"
                );
                Change::Block {
                    before: serde_json::from_str(before)?,
                    after: serde_json::from_str(after)?,
                    detail: detail.map(str::to_owned),
                    loot,
                }
            };
            edits.push(Edit {
                id,
                time: row.get(1)?,
                player: row.get(2)?,
                uuid: row.get(3)?,
                loc: Location {
                    world: row.get(4)?,
                    xyz,
                },
                action,
                change,
                rolled_by: row.get(11)?,
            });
        }
        Ok(edits)
    }
}
