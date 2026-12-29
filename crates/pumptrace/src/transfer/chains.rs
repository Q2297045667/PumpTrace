use super::Transfer;
use crate::{
    items,
    storage::{Change, Edit, Location, Loot, Store},
};

impl Transfer {
    // Block loot has no inventory counterparty. Only the matching change
    // to the block can authorize creating or removing these ground stacks.
    pub(crate) fn block_drops(
        loc: &Location,
        entries: impl Iterator<Item = (i64, Loot)>,
        restore: bool,
    ) -> Option<Self> {
        let mut result = Self::default();
        for (edit, loot) in entries {
            let drops = match loot {
                Loot::None => continue,
                Loot::Unresolved => return None,
                Loot::Linked(drops) => drops,
            };
            for mut d in drops {
                let Store::Ground(id) = &d.store else {
                    return None;
                };
                if result.ground.insert(id.clone(), loc.clone()).is_some() {
                    return None;
                }
                if !restore {
                    std::mem::swap(&mut d.before, &mut d.after);
                }
                result
                    .slots
                    .insert((d.store.clone(), d.slot), (d, vec![edit]));
            }
        }
        Some(result)
    }

    pub fn new(rows: Vec<Edit>, restore: bool) -> Option<Self> {
        let mut result = Self::default();
        let mut only_transfers = true;
        for row in rows {
            only_transfers &= crate::storage::participants(&row).is_ok();
            let Change::Items(deltas) = row.change else {
                return None;
            };
            // Reject an unpaired movement even if another row in this batch balances it.
            if row.action.ground() {
                if !Self::linked(row.action, &deltas) {
                    return None;
                }
                for d in &deltas {
                    if let Store::Ground(id) = &d.store {
                        let at = Location {
                            world: row.loc.world.clone(),
                            xyz: d.ground_xyz?,
                        };
                        // Rows arrive newest first. Restore the original position of
                        // a consumed UUID even when it moved between transactions.
                        if let Some(saved) = result.ground.get_mut(id) {
                            if saved.world != at.world {
                                return None;
                            }
                            if !restore {
                                *saved = at;
                            }
                        } else {
                            result.ground.insert(id.clone(), at);
                        }
                    }
                }
            } else if items::missing_destination(&deltas)
                || deltas.iter().any(|d| matches!(d.store, Store::Ground(_)))
            {
                return None;
            }
            result.ids.push(row.id);
            for d in deltas {
                let key = (d.store.clone(), d.slot);
                if let Some((newer, ids)) = result.slots.get_mut(&key) {
                    if newer.before != d.after {
                        return None;
                    }
                    newer.before = d.before;
                    ids.push(row.id);
                } else {
                    result.slots.insert(key, (d, vec![row.id]));
                }
            }
        }
        if super::custody::cross_player(result.slots.keys().map(|(store, _)| store))
            && !only_transfers
        {
            return None;
        }
        for (d, _) in result.slots.values_mut() {
            if matches!(d.store, Store::Player(_))
                && d.slot == items::CURSOR
                && (d.before.is_some() || d.after.is_some())
            {
                return None;
            }
            if !restore {
                std::mem::swap(&mut d.before, &mut d.after);
            }
        }
        Some(result)
    }

    pub fn changes_totals(&self) -> bool {
        items::changes_totals(self.slots.values().map(|(d, _)| d))
    }
}
