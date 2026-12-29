//! SQL dialect differences for the two remote backends.
use super::{
    Database, Kind, Row, Transaction, Value, params,
    schema::{INDEXES, SCHEMA},
};
use crate::storage::read::{SLOT_COLUMNS, SlotRows};
use anyhow::{Result, ensure};
use std::borrow::Cow;

pub(super) const MYSQL_PORT: u16 = 3306;
pub(super) const POSTGRES_PORT: u16 = 5432;
pub(super) const MYSQL_PROFILE_CONFLICT: (&str, &str) =
    ("AS incoming ON DUPLICATE KEY UPDATE", "incoming");
pub(super) const MYSQL_KEEP_SEQUENCE: &str = "ON DUPLICATE KEY UPDATE last_id=last_id";

pub(super) fn install_mysql(db: &Database) -> Result<()> {
    // MySQL implicitly commits DDL and lacks CREATE INDEX IF NOT EXISTS.
    db.execute_batch(&SCHEMA.replace(" TEXT", " MEDIUMTEXT").replace(
        ");",
        ") ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;",
    ))?;
    let rows = db.query(
        "SELECT DISTINCT table_name,index_name FROM information_schema.statistics
         WHERE table_schema=database()",
        &[],
    )?;
    for (name, columns) in INDEXES {
        let table = columns.split_once('(').map_or(*columns, |pair| pair.0);
        if !rows
            .iter()
            .any(|r| r.text(0).ok() == Some(table) && r.text(1).ok() == Some(name))
        {
            db.execute(&format!("CREATE INDEX {name} ON {columns}"), &[])?;
        }
    }

    Ok(())
}

// MySQL lacks UPDATE ... RETURNING. Keep both statements on the same transaction.
pub(super) fn advance_mysql_sequence(
    tx: &Transaction<'_>,
    update: &str,
    count: i64,
    kind: &str,
) -> Result<i64> {
    ensure!(
        tx.execute(update, params![count, kind])? == 1,
        "missing sequence"
    );
    tx.query_row(
        "SELECT last_id FROM sequences WHERE kind=?",
        params![kind],
        |r| r.get(0),
    )
}

// The journal builds literal prefix and sign-line tests with SQLite's instr.
// Parameters are bound separately, so their contents are never rewritten.
pub(super) fn postgres_query_template(sql: &str) -> Cow<'_, str> {
    if sql.contains("instr(") {
        Cow::Owned(sql.replace("instr(", "strpos("))
    } else {
        Cow::Borrowed(sql)
    }
}

impl Database {
    pub(in crate::storage) fn postgres(&self) -> bool {
        matches!(self, Self::Remote(_, Kind::Postgres))
    }

    // Page the edit IDs first. A transaction can span many slots, and its
    // block snapshots must only cross the wire once, even for a full chest.
    pub(in crate::storage) fn resource_page(
        &self,
        page: &str,
        args: &[Value],
    ) -> Result<(Vec<Row>, SlotRows)> {
        let sql = format!(
            "SELECT p.id,p.time,p.player,p.uuid,p.world,p.x,p.y,p.z,p.action,
                CASE WHEN s.n>1 THEN NULL ELSE p.before_state END,
                CASE WHEN s.n>1 THEN NULL ELSE p.after_state END,
                p.rolled_by,CASE WHEN s.n>1 THEN NULL ELSE p.detail END,p.block,p.loot_count,s.*
             FROM ({page}) p LEFT JOIN LATERAL (
                SELECT {SLOT_COLUMNS},row_number() OVER (ORDER BY owner,slot) AS n
                FROM item_slots WHERE edit=p.id
             ) s ON true ORDER BY p.id DESC,s.n"
        );
        let mut edits = Vec::new();
        let mut slots = SlotRows::new();
        let mut previous = None;
        for mut row in self.query(&sql, args)? {
            let id = row.get::<i64>(0)?;
            const EDIT_COLUMNS: usize = 15;
            if row.optional(EDIT_COLUMNS)?.is_some() {
                slots
                    .entry(id)
                    .or_default()
                    .push(Row(row.0.split_off(EDIT_COLUMNS)));
            }
            if previous != Some(id) {
                previous = Some(id);
                edits.push(row);
            }
        }
        Ok((edits, slots))
    }
}
