use super::{Database, params, placeholders, remote};
use anyhow::{Result, ensure};
use pumptrace_storage::Value;
use std::ops::Deref;

impl Database {
    pub fn transaction(&self) -> Result<Transaction<'_>> {
        match self {
            Self::Local(db) => db.execute_batch("BEGIN IMMEDIATE")?,
            Self::Remote(db, _) => db.borrow_mut().begin()?,
        }
        Ok(Transaction {
            db: self,
            committed: false,
        })
    }
}

pub(crate) struct Transaction<'a> {
    db: &'a Database,
    committed: bool,
}

impl Deref for Transaction<'_> {
    type Target = Database;
    fn deref(&self) -> &Self::Target {
        self.db
    }
}

impl Transaction<'_> {
    pub fn commit(mut self) -> Result<()> {
        match self.db {
            Database::Local(db) => db.execute_batch("COMMIT")?,
            Database::Remote(db, _) => db.borrow_mut().commit()?,
        }
        self.committed = true;
        Ok(())
    }

    pub(in crate::storage) fn upsert_profile(&self, values: &[Value]) -> Result<usize> {
        let (clause, row) = if self.mysql() {
            remote::MYSQL_PROFILE_CONFLICT
        } else {
            ("ON CONFLICT(uuid) DO UPDATE SET", "excluded")
        };
        self.execute(
            &format!(
                "INSERT INTO profiles(uuid,name,world,captured,revision,protected,inventory,ender)
                    VALUES (?,?,?,?,?,?,?,?) {clause} name={row}.name, world={row}.world,
                    captured={row}.captured, revision={row}.revision, protected={row}.protected,
                    inventory={row}.inventory, ender={row}.ender"
            ),
            values,
        )
    }

    // Allocate a contiguous range in the same transaction as the bulk insert.
    // Purging the last row must never let an old confirmation refer to a new edit.
    pub fn reserve(&self, kind: &str, count: usize) -> Result<i64> {
        let count = i64::try_from(count)?;
        let update = "UPDATE sequences SET last_id=last_id+? WHERE kind=?";
        let end: i64 = if self.mysql() {
            remote::advance_mysql_sequence(self, update, count, kind)?
        } else {
            self.query_row(
                &format!("{update} RETURNING last_id"),
                params![count, kind],
                |r| r.get(0),
            )?
        };
        Ok(end - count + 1)
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if !self.committed {
            match self.db {
                Database::Local(db) => {
                    let _ = db.execute_batch("ROLLBACK");
                }
                Database::Remote(db, _) => {
                    let _ = db.borrow_mut().rollback();
                }
            }
        }
    }
}

pub(in crate::storage) struct Insert<'a> {
    prefix: &'a str,
    values: Vec<Value>,
    bytes: usize,
    rows: usize,
}

impl<'a> Insert<'a> {
    pub fn new(prefix: &'a str) -> Self {
        Self {
            prefix,
            values: vec![],
            bytes: 0,
            rows: 0,
        }
    }

    pub fn push<const N: usize>(&mut self, values: [Value; N]) {
        self.bytes += values.iter().map(Value::estimated_bytes).sum::<usize>();
        self.values.extend(values);
        self.rows += 1;
    }

    pub fn full(&self) -> bool {
        self.rows >= 128 || self.bytes >= 512 * 1024
    }

    // Child tables reference their parent edit even when a wide row fills a child batch first.
    pub fn flush_children(&mut self, tx: &Transaction<'_>, edits: &mut Insert<'_>) -> Result<()> {
        if self.full() {
            edits.flush(tx)?;
            self.flush(tx)?;
        }
        Ok(())
    }

    pub fn flush(&mut self, tx: &Transaction<'_>) -> Result<()> {
        if self.rows == 0 {
            return Ok(());
        }
        let tuple = format!("({})", placeholders(self.values.len() / self.rows));
        let sql = format!(
            "{} VALUES {}",
            self.prefix,
            std::iter::repeat_n(tuple.as_str(), self.rows)
                .collect::<Vec<_>>()
                .join(",")
        );
        ensure!(
            tx.execute(&sql, &self.values)? == self.rows,
            "incomplete bulk insert"
        );
        self.rows = 0;
        self.bytes = 0;
        self.values.clear();
        Ok(())
    }
}
