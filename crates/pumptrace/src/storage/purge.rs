use super::{Database, Journal, params, placeholders};
use crate::filter::Filter;
use anyhow::{Result, ensure};
use pumptrace_storage::Value;

// Each candidate can depend on MAX_DELTAS slots, the other candidates in this
// page, a prior block and a retained container. Keep the result under MAX_ROWS.
const PAGE: usize = 128;
const _: () = assert!(PAGE * (super::MAX_DELTAS + PAGE + 2) <= pumptrace_storage::MAX_ROWS);

pub(crate) struct Purge {
    cutoff: i64,
    pub(crate) filter: Filter,
    pub(crate) ids: Vec<i64>,
}

impl Purge {
    pub(crate) fn preview(db: &Journal, cutoff: i64, filter: Filter, limit: usize) -> Result<Self> {
        let mut plan = Self {
            cutoff,
            filter,
            ids: Vec::new(),
        };
        plan.ids = plan.select(&db.0, limit)?;
        Ok(plan)
    }

    fn select(&self, db: &Database, limit: usize) -> Result<Vec<i64>> {
        // Purging by material always targets the block or victim, never its loot.
        let mut filter = self.filter.clone();
        if filter.action.is_none() && filter.item.is_some() {
            filter.block = filter.item.take();
        }
        let (mut sql, mut args) = Journal::selection(&filter, self.cutoff, false, None)?;
        sql.push_str(
            " AND time < ? AND rolled_by IS NULL AND NOT EXISTS (
            SELECT 1 FROM members WHERE edit=edits.id)",
        );
        args.push(self.cutoff.into());
        if self.filter.action.is_none()
            && !self.filter.blocks_only
            && (self.filter.item.is_some()
                || !self.filter.exclude_resources.is_empty()
                || self.filter.radius.is_some())
        {
            sql.push_str(" AND action IN ('place','break','natural','explosion','kill')");
        }
        // Fetch dependencies in batches. Only prefixes with no retained predecessor
        // can be removed, including container histories at a replaced block.
        let mut ids = Vec::new();
        let mut cursor = 0i64;
        while ids.len() < limit {
            let mut page = args.clone();
            page.push(cursor.into());
            let rows = db.query(
                &format!("SELECT id FROM ({sql} AND id>?) c ORDER BY id LIMIT {PAGE}"),
                &page,
            )?;
            if rows.is_empty() {
                break;
            }
            let keys = rows
                .iter()
                .map(|r| r.get::<i64>(0))
                .collect::<Result<Vec<_>>>()?;
            let mut values = keys.iter().copied().map(Value::from).collect::<Vec<_>>();
            let list = placeholders(keys.len());
            // Outside this page, any earlier container transaction not already
            // selected pins the block. One blocker suffices no matter how long
            // the history is. Inside the page, resolve each dependency in order.
            let covered = placeholders(keys.len() + ids.len());
            values.extend(keys.iter().chain(&ids).copied().map(Value::from));
            let container = "s.x=e.x AND s.y=e.y AND s.z=e.z AND s.personal=0
                             AND s.container IS NOT NULL AND s.edit<e.id AND prev.world=e.world";
            let prior = db.query(
                &format!(
                    "WITH candidates AS (SELECT id,world,x,y,z,before_state IS NOT NULL AS is_block FROM edits WHERE id IN ({list}))
                     SELECT e.id,(SELECT max(b.id) FROM edits b
                        WHERE b.world=e.world AND b.x=e.x AND b.y=e.y AND b.z=e.z
                          AND b.before_state IS NOT NULL AND b.id<e.id)
                     FROM candidates e WHERE e.is_block
                     UNION ALL
                     SELECT e.id,0 FROM candidates e WHERE e.is_block AND EXISTS(
                        SELECT 1 FROM item_slots s JOIN edits prev ON prev.id=s.edit
                        WHERE {container} AND s.edit NOT IN ({covered}))
                     UNION ALL
                     SELECT DISTINCT e.id,s.edit FROM candidates prev JOIN item_slots s ON s.edit=prev.id
                     JOIN candidates e ON {container} WHERE e.is_block
                     UNION ALL
                     SELECT s.edit,(SELECT max(prev.edit) FROM item_slots prev
                             WHERE prev.owner=s.owner AND prev.slot=s.slot AND prev.edit<s.edit)
                     FROM item_slots s JOIN candidates c ON c.id=s.edit"
                ),
                &values,
            )?;
            let mut dependencies = std::collections::HashMap::<i64, Vec<i64>>::new();
            for row in prior {
                if let Some(prev) = row.get(1)? {
                    dependencies.entry(row.get(0)?).or_default().push(prev);
                }
            }
            for id in keys {
                cursor = id;
                if dependencies
                    .get(&id)
                    .is_none_or(|deps| deps.iter().all(|prev| ids.binary_search(prev).is_ok()))
                {
                    ids.push(id);
                    if ids.len() == limit {
                        break;
                    }
                }
            }
            if rows.len() < PAGE {
                break;
            }
        }
        Ok(ids)
    }

    pub(crate) fn execute(&self, db: &mut Journal) -> Result<usize> {
        db.invalidate_reports();
        let tx = db.0.transaction()?;
        if self.select(&tx, self.ids.len())? != self.ids {
            return Ok(0);
        }
        let ids = self
            .ids
            .iter()
            .copied()
            .map(Value::from)
            .collect::<Vec<_>>();
        let list = placeholders(ids.len());
        tx.execute(
            &format!("DELETE FROM item_slots WHERE edit IN ({list})"),
            &ids,
        )?;
        let removed = tx.execute(&format!("DELETE FROM edits WHERE id IN ({list})"), &ids)?;
        ensure!(removed == self.ids.len(), "history changed during purge");
        ensure!(
            tx.execute(
                "UPDATE sequences SET removed=removed+? WHERE kind='edits'",
                params![i64::try_from(removed)?]
            )? == 1,
            "missing history sequence"
        );
        tx.commit()?;
        Ok(removed)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn busy_container_history_does_not_block_unrelated_purge() -> Result<()> {
        exercise(&mut Journal::open(Path::new(":memory:"))?)
    }

    pub(in crate::storage) fn exercise(db: &mut Journal) -> Result<()> {
        use crate::storage::{
            Store,
            tests::{place, transfer},
        };
        let block = |xyz| {
            let mut edit = place("Alex", xyz);
            edit.loc.world = "busy".into();
            edit
        };
        let loc = block([1, 2, 3]).loc;
        let chest = Store::Container(loc.clone(), "minecraft:chest".into());
        let player = Store::Player("PurgeQA".into());
        // Enumerating each container predecessor per replacement exceeds MAX_ROWS.
        let mut edits = (0..257)
            .map(|_| transfer(&loc, &player, &chest))
            .collect::<Result<Vec<_>>>()?;
        edits.extend((0..256).map(|_| block(loc.xyz)));
        edits.push(block([4, 5, 6]));
        let first = db.insert_edits(&edits, &[], false, &[])?;
        let mut filter = Filter {
            blocks_only: true,
            world: Some(loc.world),
            ..Filter::default()
        };
        let plan = Purge::preview(db, 101, filter.clone(), 8)?;
        assert_eq!(plan.ids, [first + 513]);
        assert_eq!(plan.execute(db)?, 1);
        // Once the container prefix is included, later pages can remove the blocks too.
        filter.blocks_only = false;
        let all = Purge::preview(db, 101, filter, 512)?;
        assert_eq!(all.ids.len(), 512);
        assert_eq!(all.execute(db)?, 512);
        Ok(())
    }

    #[test]
    fn purge_keeps_chains_and_rechecks_the_confirmed_ids() -> Result<()> {
        let mut db = Journal::open(Path::new(":memory:"))?;
        db.0.execute_batch(
            "INSERT INTO edits(time,player,uuid,world,x,y,z,action) VALUES
                (1,'p','p','w',1,2,3,'container'), (2,'p','p','w',1,2,3,'container');
             INSERT INTO item_slots(edit,owner,container,personal,slot,x,y,z,after_item,after_data,store_kind)
                SELECT id,'chest','chest',0,0,x,y,z,'apple','{}','container' FROM edits;
             INSERT INTO edits(time,player,uuid,world,x,y,z,action,block,before_state,after_state) VALUES
                (3,'p','p','w',1,2,3,'break','chest','{}','{}'),
                (4,'p','p','w',8,2,3,'place','stone','{}','{}'),
                (5,'p','p','w',8,2,3,'break','stone','{}','{}'),
                (6,'p','p','w',9,2,3,'place','stone','{}','{}'),
                (2,'p','p','other',9,2,3,'place','stone','{}','{}');",
        )?;
        db.begin(7, "Op", "op", None, [1].into_iter())?;
        let world = || Filter {
            world: Some("w".into()),
            ..Filter::default()
        };
        db.0.execute("INSERT INTO edits(time,player,uuid,world,x,y,z,action,block,before_state,after_state,detail)
                      VALUES (1,'p','p','w',8,2,4,'sign','oak_sign','{}','{}','front test')", &[])?;
        db.0.execute_batch(
            "UPDATE sequences SET last_id=8 WHERE kind='edits';
             INSERT INTO resource_hits(edit,resource,actor,world,time,kind,visibility)
             SELECT id,block,player,world,time,1,0 FROM edits WHERE block IS NOT NULL;",
        )?;
        let excluded = Filter {
            exclude_resources: vec!["stone".into()],
            sensitive: true,
            ..world()
        };
        assert!(Purge::preview(&db, 6, excluded, 8)?.ids.is_empty());
        let filter = Filter {
            item: Some("stone".into()),
            radius: Some(0),
            at: Some([8, 2, 3]),
            ..world()
        };
        assert_eq!(Purge::preview(&db, 6, filter, 8)?.ids, [4, 5]);
        let plan = Purge::preview(&db, 6, world(), 8)?;
        // The pending slot pins its successor and the subsequent block replacement.
        assert_eq!(plan.ids, [4, 5]);
        db.begin(8, "Op", "op", None, [5].into_iter())?;
        assert_eq!(plan.execute(&mut db)?, 0);
        assert_eq!(db.stats()?, (8, 2, 0, 0));
        let plan = Purge::preview(&db, 6, world(), 8)?;
        assert_eq!(plan.ids, [4]);
        let stone = Filter {
            item: Some("stone".into()),
            ..world()
        };
        assert_eq!(db.report(&stone, 10, false)?.0, 3);
        assert_eq!(plan.execute(&mut db)?, 1);
        assert_eq!(db.stats()?, (7, 2, 0, 0));
        assert_eq!(db.report(&stone, 10, false)?.0, 2);
        Ok(())
    }
}
