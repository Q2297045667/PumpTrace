mod append;
mod batches;
mod database;
mod history;
mod holds;
#[cfg(test)]
mod integration;
mod intents;
mod model;
mod operations;
mod profiles;
pub(crate) mod purge;
mod read;
mod reports;
mod resources;
mod selection;
mod slots;
#[cfg(test)]
mod tests;

use crate::{
    filter::{Action, Filter},
    items::Stack,
};
use anyhow::{Result, ensure};
pub(crate) use database::DatabaseConfig;
use database::{Database, Insert, Row, params, placeholders};
use pumptrace_storage::Value;
use std::collections::HashMap;
use std::path::Path;

pub(crate) use holds::{Hold, MAX_OWNERS, participants};
pub use model::{Batch, Change, Content, Delta, Edit, Location, Loot, State, Store};

pub struct Journal(Database, reports::Cache);

const MAX_DELTAS: usize = 256;

const MAX_QUERY_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_BATCH: usize = 512;
const SELECT_EDITS: &str = "SELECT id,time,player,uuid,world,x,y,z,action,before_state,after_state,rolled_by,detail,block,loot_count FROM edits";

impl Journal {
    pub fn connect(dir: &Path, config: &DatabaseConfig) -> Result<Self> {
        Self::initialize(config.connect(dir)?)
    }
    #[cfg(test)]
    pub fn open(path: &Path) -> Result<Self> {
        Self::initialize(Database::local(path)?)
    }

    fn initialize(db: Database) -> Result<Self> {
        db.install()?;
        Ok(Self(db, reports::Cache::default()))
    }

    pub(crate) fn identity(&self, generate: impl FnOnce() -> String) -> Result<String> {
        let database: String = match self.0.optional(
            "SELECT identity_key FROM journal_identity WHERE singleton=1",
            &[],
            |r| r.get(0),
        )? {
            Some(id) => id,
            None => {
                let id = generate();
                self.0.execute(
                    "INSERT INTO journal_identity(singleton,identity_key) VALUES(1,?)",
                    params![id],
                )?;
                id
            }
        };
        ensure!(
            crate::filter::is_uuid(&database),
            "invalid history identity"
        );
        Ok(database)
    }

    pub fn stats(&self) -> Result<(i64, i64, i64, i64)> {
        self.0.query_row(
            "SELECT (SELECT last_id-removed FROM sequences WHERE kind='edits') -
                    (SELECT count(*) FROM edits WHERE unconfirmed=1),
                (SELECT count(*) FROM members WHERE done IS NULL) + (SELECT count(*) FROM edits WHERE unconfirmed=1),
                (SELECT count(*) FROM queued q JOIN members m ON q.batch=m.batch WHERE m.done IS NULL),
                (SELECT count(*) FROM offline_changes)",
            &[], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))
        )
    }
}
