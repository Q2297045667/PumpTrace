use super::*;
use resources::BLOCK;
use std::collections::BTreeMap;

impl Journal {
    #[cfg(test)]
    pub fn append(&mut self, edits: &[Edit]) -> Result<()> {
        self.append_batches(edits, &[])
    }

    pub(crate) fn append_batches(
        &mut self,
        edits: &[Edit],
        receipts: &[(usize, &str)],
    ) -> Result<()> {
        if edits.is_empty() {
            return Ok(());
        }
        self.invalidate_reports();
        self.insert_edits(edits, receipts, false, &[]).map(|_| ())
    }

    // A direct inventory operation can fail after a debit. Record every endpoint
    // before touching the world, but never expose a partial transfer for replay.
    pub(crate) fn stage_inventory(&self, edit: Edit) -> Result<i64> {
        ensure!(
            matches!(edit.change, Change::Items(_)),
            "expected inventory edit"
        );
        self.insert_edits(&[edit], &[], true, &[])
    }

    pub(crate) fn confirm_inventory(&self, id: i64) -> Result<()> {
        self.invalidate_reports();
        let tx = self.0.transaction()?;
        ensure!(
            tx.execute(
                "UPDATE edits SET unconfirmed=0 WHERE id=? AND unconfirmed=1
                 AND NOT EXISTS (SELECT 1 FROM transfer_holds WHERE edit=?)",
                params![id, id]
            )? == 1,
            "inventory edit is not staged"
        );
        resources::confirm(&tx, id)?;
        tx.commit()
    }

    pub(super) fn insert_edits(
        &self,
        edits: &[Edit],
        mut receipts: &[(usize, &str)],
        staged: bool,
        tokens: &[String],
    ) -> Result<i64> {
        let tx = self.0.transaction()?;
        let first = tx.reserve("edits", edits.len())?;
        let mut insert = Insert::new(
            "INSERT INTO edits(id,time,player,uuid,world,x,y,z,action,block,before_state,after_state,detail,loot_count,receipt,unconfirmed)",
        );
        let mut hits = Insert::new(
            "INSERT INTO resource_hits(edit,resource,actor,world,time,kind,visibility)",
        );
        let mut slots = Insert::new(
            "INSERT INTO item_slots(edit,owner,container,personal,slot,x,y,z,before_item,after_item,before_data,after_data,store_kind,before_count,after_count)",
        );
        for (offset, e) in edits.iter().enumerate() {
            let edit = first + i64::try_from(offset)?;
            let [x, y, z] = e.loc.xyz;
            let mut names = BTreeMap::new();
            let (block, before, after, detail, loot_count) = match &e.change {
                Change::Audit(text) => (None, None, None, Some(text), 0),
                Change::Block {
                    before,
                    after,
                    detail,
                    loot,
                } => {
                    // Natural losses summarize the block that vanished. The other
                    // side of the transition remains searchable by material.
                    let block = match e.action {
                        Action::Place => &after.name,
                        Action::Natural => {
                            let (primary, other) = match after.name.as_str() {
                                "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air" => {
                                    (&before.name, &after.name)
                                }
                                _ => (&after.name, &before.name),
                            };
                            names.insert(other.as_str(), BLOCK);
                            primary
                        }
                        _ => &before.name,
                    };
                    (
                        Some(block),
                        Some(serde_json::to_string(before)?),
                        Some(serde_json::to_string(after)?),
                        detail.as_ref(),
                        loot.checked_count(e.loc.xyz)?,
                    )
                }
                Change::Items(deltas) => (
                    deltas.iter().find_map(|d| match &d.store {
                        Store::Container(_, name) => Some(name),
                        _ => None,
                    }),
                    None,
                    None,
                    None,
                    0,
                ),
            };
            let material = match e.action {
                Action::Kill | Action::Spawn | Action::Interact | Action::Piston => {
                    detail.and_then(|s| s.split(' ').next())
                }
                _ => None,
            };
            // Entity interactions include the UUID after the identifier. They are
            // searchable by type, but must not turn into inspectable blocks.
            let block = match e.action {
                Action::Piston => material,
                Action::Interact if detail.is_some_and(|s| !s.contains(' ')) => material,
                _ => block.map(String::as_str),
            };
            if let Some(name) = block.or(material) {
                names.insert(name, BLOCK);
            }
            let receipt = if let Some((&(start, key), rest)) = receipts.split_first()
                && start == offset
            {
                receipts = rest;
                Some(key)
            } else {
                None
            };
            insert.push(database::values![
                edit,
                e.time,
                e.player,
                e.uuid,
                e.loc.world,
                x,
                y,
                z,
                e.action.as_str(),
                block,
                before,
                after,
                detail,
                loot_count,
                receipt,
                staged
            ]);
            if insert.full() {
                insert.flush(&tx)?;
            }
            if let Change::Items(deltas)
            | Change::Block {
                loot: Loot::Linked(deltas),
                ..
            } = &e.change
            {
                ensure!(
                    (1..=MAX_DELTAS).contains(&deltas.len()),
                    "invalid transaction size"
                );

                for delta in deltas {
                    slots::push(&mut slots, edit, &e.loc, delta, &mut names)?;
                    slots.flush_children(&tx, &mut insert)?;
                }
            }
            resources::index(&tx, &mut insert, &mut hits, edit, e, names, staged)?;
        }
        ensure!(receipts.is_empty(), "invalid receipt offsets");
        insert.flush(&tx)?;
        hits.flush(&tx)?;
        slots.flush(&tx)?;
        if !tokens.is_empty() {
            holds::reserve(&tx, first, edits, tokens)?;
        }
        tx.commit()?;
        Ok(first)
    }

    pub fn received(&self, receipt: &str) -> Result<bool> {
        self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM edits WHERE receipt=?)",
            params![receipt],
            |r| r.get(0),
        )
    }
}
