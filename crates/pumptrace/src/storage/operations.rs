use super::{Batch, Edit, Journal, Location, SELECT_EDITS, params};
use crate::{filter::Filter, now};
use anyhow::Result;

impl Journal {
    pub(crate) fn rolled(&self, filter: &Filter, limit: usize) -> Result<Vec<Edit>> {
        let (mut sql, mut args) = Self::selection(filter, now(), false, None)?;
        sql.push_str(" AND rolled_by IS NOT NULL");
        if filter.action.is_none() {
            sql.push_str(" AND action IN ('place','break')");
        }
        sql.push_str(" ORDER BY id DESC LIMIT ?");
        args.push((limit as i64 + 1).into());
        self.read_edits(self.0.query(&sql, &args)?)
    }

    pub fn recent(&self, limit: usize) -> Result<Vec<Batch>> {
        self.0.query(
            "SELECT b.id,b.time,b.operator,b.source,sum(CASE WHEN m.done=1 THEN 1 ELSE 0 END),sum(CASE WHEN m.done=0 THEN 1 ELSE 0 END),count(*)-count(m.done),
             EXISTS(SELECT 1 FROM queued WHERE batch=b.id)
             FROM batches b JOIN members m ON b.id=m.batch GROUP BY b.id ORDER BY b.id DESC LIMIT ?",
            params![i64::try_from(limit)?])?.iter().map(|r| {
            Ok(Batch {
                id: r.get(0)?,
                time: r.get(1)?,
                operator: r.get(2)?,
                source: r.get(3)?,
                done: r.get(4)?,
                skipped: r.get(5)?,
                pending: r.get(6)?,
                queued: r.get(7)?,
            })
        }).collect()
    }

    pub(crate) fn last_batch(&self, owner: &str) -> Result<Option<(i64, bool)>> {
        self.0.optional(
            "SELECT b.id, b.source IS NOT NULL FROM batches b WHERE b.operator_uuid=?
                 AND EXISTS(SELECT 1 FROM members WHERE batch=b.id AND done=1)
                 AND NOT EXISTS(SELECT 1 FROM members WHERE batch=b.id AND done IS NULL)
                 ORDER BY b.id DESC LIMIT 1",
            params![owner],
            |row| Ok((row.get::<i64>(0)?, row.get::<bool>(1)?)),
        )
    }

    pub(crate) fn successful_members(&self, batch: i64, limit: usize) -> Result<Vec<Edit>> {
        let sql = format!(
            "{SELECT_EDITS} WHERE id IN (SELECT edit FROM members WHERE batch=? AND done=1)
                 ORDER BY id DESC LIMIT ?"
        );
        self.read_edits(
            self.0
                .query(&sql, params![batch, i64::try_from(limit)? + 1])?,
        )
    }

    pub(crate) fn destination(&self, id: i64) -> Result<Option<(Location, bool)>> {
        self.0.optional(
            "SELECT world,x,y,z, action IN ('chat','command','sign') FROM edits WHERE id=? AND unconfirmed=0",
            params![id],
            |row| {
                Ok((
                    Location {
                        world: row.get(0)?,
                        xyz: [row.get(1)?, row.get(2)?, row.get(3)?],
                    },
                    row.get::<bool>(4)?,
                ))
            },
        )
    }
}
