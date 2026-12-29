use super::{
    Endpoint, Update, Updates, WriteOutcome,
    endpoint::{rebase, write_all},
};
use crate::{
    Trace,
    filter::Action,
    items::{self, Slots},
    now,
    rollback::Applying,
    storage::{Change, Edit, Location, Store},
    warn,
};
use anyhow::{Result, ensure};
use pumpkin_plugin_api::Server;

impl Trace {
    /// Apply a direct inventory edit using the same debit-first path as rollback.
    pub(crate) async fn edit_stores(
        &self,
        server: &Server,
        changes: Vec<(Store, Slots, Slots)>,
        actor: &str,
        actor_id: &str,
        loc: Location,
    ) -> Result<WriteOutcome> {
        let mut updates = Updates::new();
        let mut deltas = Vec::new();
        let mut action = Action::Inventory;
        for (store, before, after) in changes {
            if before == after {
                continue;
            }
            match &store {
                Store::Player(_) if items::valid_player_slots(&before, &after) => {}
                Store::Ender(_) => action = Action::Container,
                _ => return Ok(WriteOutcome::Conflict),
            }
            ensure!(
                !updates.contains_key(&store),
                "duplicate inventory endpoint"
            );
            let Some(live) = Endpoint::resolve(server, &store, &Default::default()) else {
                return Ok(WriteOutcome::Conflict);
            };
            if live.read().await? != before {
                return Ok(WriteOutcome::Conflict);
            }
            items::validate(&before, &after).await?;
            let mut cleared = before.clone();
            deltas.extend(items::take_deltas(&store, &mut cleared, &after));
            updates.insert(
                store,
                Update {
                    live,
                    before,
                    cleared,
                    after,
                },
            );
        }
        // Clearing an inventory is an explicit deletion. All transfers must balance,
        // including stack components, even if stores are owned by the same player.
        if deltas.is_empty()
            || (deltas.iter().any(|d| d.after.is_some()) && items::changes_totals(deltas.iter()))
        {
            return Ok(WriteOutcome::Conflict);
        }
        let staged = {
            let mut rt = self.lock();
            if rt.applying || rt.capture.failed || deltas.iter().any(|d| rt.tracker.unsampled(d)) {
                return Ok(WriteOutcome::Conflict);
            }
            for store in updates.keys() {
                if rt.store_busy(store) || rt.db.pending_store(store)? {
                    return Ok(WriteOutcome::Conflict);
                }
            }
            let id = rt.db.stage_inventory(Edit {
                id: 0,
                time: now(),
                player: actor.to_owned(),
                uuid: actor_id.to_owned(),
                loc,
                action,
                change: Change::Items(deltas),
                rolled_by: None,
            })?;
            rt.applying = true;
            rt.tracker.replay.extend(updates.keys().cloned());
            id
        };
        let _applying = Applying(self);
        let result = write_all(self, server, &updates).await;
        let mut rt = self.lock();
        rebase(&mut rt, updates, result.is_ok());
        if let Err(error) = result.and_then(|()| rt.db.confirm_inventory(staged)) {
            // Never retry a debit or credit when either the world or its final
            // database acknowledgment is uncertain.
            warn(format!(
                "inventory edit #{staged} by {actor} requires manual review: {error:#}"
            ));
            return Ok(WriteOutcome::Pending);
        }
        Ok(WriteOutcome::Complete)
    }
}
