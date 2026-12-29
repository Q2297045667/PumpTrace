use super::{Endpoint, Transfer, Update, Updates};
use crate::{Trace, items, storage::Store, warn};
use anyhow::Result;
use pumpkin_plugin_api::Server;

impl Transfer {
    pub(super) fn current(
        &self,
        rt: &crate::Runtime,
        source: Option<i64>,
        batch: Option<i64>,
    ) -> Result<bool> {
        let stores = self.slots.keys().map(|(s, _)| s);
        if super::custody::cross_player(stores.clone())
            && (super::custody::owner_count(stores.clone()) > crate::storage::MAX_OWNERS
                || self.changes_totals()
                || batch.is_none() && !rt.db.transfer_conflicts(stores)?.is_empty())
        {
            return Ok(false);
        }
        let mut slots = Vec::with_capacity(self.slots.len());
        let mut previous = None;
        for (delta, ids) in self.slots.values() {
            if rt.tracker.unsampled(delta) {
                return Ok(false);
            }
            if previous != Some(&delta.store) {
                if rt.capture.failed || rt.store_busy(&delta.store) {
                    return Ok(false);
                }
                previous = Some(&delta.store);
            }
            slots.push((&delta.store, delta.slot, ids.as_slice()));
        }
        rt.db.slots_current(&slots, source, batch)
    }

    pub(super) async fn prepare(
        &self,
        trace: &Trace,
        server: &Server,
        source: Option<i64>,
        batch: Option<i64>,
    ) -> Result<Option<Updates>> {
        if !self.current(&trace.lock(), source, batch)? {
            return Ok(None);
        }
        let mut updates = Updates::new();
        for (d, _) in self.slots.values() {
            let update = match updates.entry(d.store.clone()) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => {
                    let Some(live) = Endpoint::resolve(server, &d.store, &self.ground) else {
                        return Ok(None);
                    };
                    let Ok(before) = live.read().await else {
                        return Ok(None);
                    };
                    e.insert(Update {
                        live,
                        after: before.clone(),
                        cleared: before.clone(),
                        before,
                    })
                }
            };
            if update.before.get(d.slot) != Some(&d.before) {
                return Ok(None);
            }
            if d.before != d.after {
                // A partial pickup resizes the same UUID. Only decreases run in the debit pass.
                update.cleared[d.slot] = match (&d.store, &d.before, &d.after) {
                    (Store::Ground(_), Some(old), Some(new)) => Some(if old.count < new.count {
                        old.clone()
                    } else {
                        new.clone()
                    }),
                    _ => None,
                };
                update.after[d.slot] = d.after.clone();
            }
        }
        for u in updates.values() {
            if let Err(error) = items::validate(&u.before, &u.after).await {
                warn(format!("cannot reproduce item: {error:#}"));
                return Ok(None);
            }
        }
        Ok(Some(updates))
    }

    pub async fn eligible(
        &self,
        trace: &Trace,
        server: &Server,
        source: Option<i64>,
        batch: Option<i64>,
    ) -> Result<bool> {
        Ok(self.prepare(trace, server, source, batch).await?.is_some())
    }
}
