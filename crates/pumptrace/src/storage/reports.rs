//! Only display aggregates can be shared. Previews and mutations always read
//! live state. The bound SQL includes visibility, world and time bounds.
use super::*;
use crate::now;
use std::{
    cell::RefCell,
    collections::VecDeque,
    time::{Duration, Instant},
};

type Summary = (String, String, String, i64);
type Report = (i64, Vec<Summary>);

#[derive(PartialEq)]
struct Key {
    base: String,
    args: Vec<Value>,
    page: Option<(i64, usize)>,
}

#[derive(Default)]
pub(super) struct Cache(RefCell<VecDeque<(Instant, Key, Report)>>);

impl Cache {
    fn get(&self, key: &Key) -> Option<Report> {
        self.0
            .borrow()
            .iter()
            .rev()
            .take_while(|(created, _, _)| created.elapsed() < Duration::from_millis(250))
            .find_map(|(_, saved, value)| (key == saved).then(|| value.clone()))
    }

    fn put(&self, key: Key, report: Report) {
        let mut entries = self.0.borrow_mut();
        if entries.len() >= 32 {
            entries.pop_front();
        }
        entries.push_back((Instant::now(), key, report));
    }
}

impl Journal {
    pub(crate) fn invalidate_reports(&self) {
        self.1.0.borrow_mut().clear();
    }

    pub(crate) fn report(&self, filter: &Filter, limit: usize, summary: bool) -> Result<Report> {
        let time = now();
        let (base, args) =
            if !summary && let Some(query) = resources::lookup(filter, time, self.0.postgres()) {
                query
            } else {
                Self::selection(filter, time, false, None)?
            };
        let page = summary.then_some((filter.page, limit));
        let key = Key { base, args, page };
        if let Some(hit) = self.1.get(&key) {
            return Ok(hit);
        }
        let result = self.run_report(&key)?;
        self.1.put(key, result.clone());
        Ok(result)
    }

    fn run_report(&self, key: &Key) -> Result<Report> {
        let base = &key.base;
        let total = self.0.query_row(
            &format!("SELECT count(*) FROM ({base}) AS matched"),
            &key.args,
            |r| r.get(0),
        )?;
        let Some((page, limit)) = key.page else {
            return Ok((total, vec![]));
        };
        let mut args = key.args.clone();
        // MySQL 8.4 can lose endpoint predicates when it merges a prepared CTE
        // referenced by both sides of the UNION. DISTINCT forces materialization
        // of just the summary fields, without copying inventory or block snapshots.
        let distinct = if self.0.mysql() { "DISTINCT " } else { "" };
        let sql = format!(
            "WITH matched AS (
              SELECT {distinct}id,uuid,player,action,block,before_state IS NULL AS item_change
              FROM ({base}) AS filtered),
            deltas AS (
              SELECT s.edit,s.owner,s.slot,s.before_item AS name,-s.before_count AS delta
              FROM item_slots s JOIN matched e ON e.id=s.edit WHERE e.item_change AND s.before_item IS NOT NULL
              UNION ALL
              SELECT s.edit,s.owner,s.slot,s.after_item,s.after_count
              FROM item_slots s JOIN matched e ON e.id=s.edit WHERE e.item_change AND s.after_item IS NOT NULL),
            slots AS (SELECT edit,name,sum(delta) AS amount FROM deltas GROUP BY edit,owner,slot,name),
            totals AS (SELECT edit,name,sum(CASE WHEN amount>0 THEN amount ELSE 0 END) AS gains,
                sum(CASE WHEN amount<0 THEN -amount ELSE 0 END) AS losses FROM slots GROUP BY edit,name),
            moved AS (SELECT edit,name,CASE WHEN gains>losses THEN gains ELSE losses END AS amount FROM totals)
            SELECT e.player,e.action,coalesce(m.name,e.block,''),sum(coalesce(m.amount,1))
            FROM matched e LEFT JOIN moved m ON m.edit=e.id
            GROUP BY e.uuid,e.player,e.action,coalesce(m.name,e.block,'')
            ORDER BY 4 DESC,1,2,3,e.uuid LIMIT ? OFFSET ?");
        read::page(&mut args, page, limit)?;
        let rows = self
            .0
            .query(&sql, &args)?
            .iter()
            .map(|r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .collect::<Result<_>>()?;
        Ok((total, rows))
    }
}
