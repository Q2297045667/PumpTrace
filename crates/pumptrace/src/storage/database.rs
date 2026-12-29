//! One long-lived session per plugin instance. Transactions never switch sockets.
mod bindings;
mod config;
mod remote;
mod schema;
mod sqlite;
mod transaction;

use anyhow::{Context, Result};
pub(crate) use bindings::{Parameter, Row, params, placeholders, values};
pub(crate) use config::DatabaseConfig;
use pumptrace_storage::{Connection, Kind, Value};
use std::{borrow::Cow, cell::RefCell};
pub(super) use transaction::Insert;
pub(crate) use transaction::Transaction;

pub(crate) enum Database {
    Local(sqlite::Local),
    Remote(RefCell<Box<Connection>>, Kind),
}

impl Database {
    pub(super) fn mysql(&self) -> bool {
        matches!(self, Self::Remote(_, Kind::MySql))
    }

    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        match self {
            Self::Local(db) => db.execute_batch(sql)?,
            Self::Remote(..) => {
                for statement in sql.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                    self.execute(statement, &[])?;
                }
            }
        }
        Ok(())
    }

    pub fn execute(&self, sql: &str, args: &[Value]) -> Result<usize> {
        match self {
            Self::Local(db) => sqlite::execute(db, sql, args),
            Self::Remote(db, _) => Ok(usize::try_from(db.borrow_mut().execute(sql, args)?)?),
        }
    }

    pub fn query(&self, sql: &str, args: &[Value]) -> Result<Vec<Row>> {
        match self {
            Self::Remote(db, kind) => {
                let sql = match kind {
                    Kind::Postgres => remote::postgres_query_template(sql),
                    _ => Cow::Borrowed(sql),
                };
                Ok(db
                    .borrow_mut()
                    .query(&sql, args)?
                    .into_iter()
                    .map(Row)
                    .collect())
            }
            Self::Local(db) => sqlite::query(db, sql, args),
        }
    }

    pub fn optional<T>(
        &self,
        sql: &str,
        args: &[Value],
        read: impl FnOnce(&Row) -> Result<T>,
    ) -> Result<Option<T>> {
        self.query(sql, args)?.first().map(read).transpose()
    }
    pub fn query_row<T>(
        &self,
        sql: &str,
        args: &[Value],
        read: impl FnOnce(&Row) -> Result<T>,
    ) -> Result<T> {
        self.optional(sql, args, read)?
            .context("missing database row")
    }
}
