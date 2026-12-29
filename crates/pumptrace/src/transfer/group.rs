//! Combine independent requests from one tick. Persist no intent until session,
//! permissions, snapshots and journal conflicts have been checked again.
use super::{
    Endpoint, Update, Updates, WriteOutcome, checkpoint::Budget, custody, endpoint::rebase,
};
use crate::{
    Runtime, Trace,
    commands::{Access, edit_node, permission, protected},
    filter::Action,
    items::{self, Slots},
    now,
    rollback::Applying,
    storage::{Change, Edit, Location, Store},
    warn, world_key,
};
use anyhow::{Result, ensure};
use pumpkin_plugin_api::{Player, Server, scheduler, uuid};
use std::collections::HashSet;

pub(super) const LIMIT: usize = crate::storage::MAX_OWNERS / 2;
const MAX_BYTES: usize = 8 * 1024 * 1024;

pub(crate) struct Request {
    pub actor: String,
    pub actor_session: u32,
    pub target: String,
    pub target_session: u32,
    pub name: String,
    pub loc: Location,
    pub ender: bool,
    pub armor: bool,
    pub operation: String,
    pub changes: Vec<(Store, Slots, Slots)>,
}

#[derive(Default)]
pub(crate) struct Group {
    requests: Vec<Request>,
    bytes: usize,
    pub(super) waiting: HashSet<String>,
}

fn online(server: &Server, id: &str, session: u32) -> Option<Player> {
    server
        .get_player_by_uuid(uuid::parse(id)?)
        .filter(|p| p.as_entity().get_id() == session && !items::busy(p))
}

impl Request {
    fn involves(&self, id: &str) -> bool {
        self.actor == id || self.target == id
    }

    async fn prepare(
        &self,
        trace: &Trace,
        server: &Server,
        token: &str,
        budget: &mut Budget,
    ) -> Result<Option<(Edit, Updates)>> {
        let (Some(actor), Some(target)) = (
            online(server, &self.actor, self.actor_session),
            online(server, &self.target, self.target_session),
        ) else {
            return Ok(None);
        };
        if world_key(&target.get_world()) != self.loc.world
            || !actor
                .has_permission(permission(edit_node(self.ender)))
                .await
            || (self.armor && !actor.has_permission(permission("openinv.armor")).await)
            || !Access::load(self.ender, &actor)
                .await
                .is_some_and(|a| a.allows(false, &self.loc.world, protected(&target)))
        {
            return Ok(None);
        }
        let mut updates = Updates::new();
        let mut deltas = Vec::new();
        for (store, before, after) in &self.changes {
            let Some(live) = Endpoint::resolve(server, store, &Default::default()) else {
                return Ok(None);
            };
            if live.read().await? != *before {
                return Ok(None);
            }
            let mut cleared = before.clone();
            deltas.extend(items::take_deltas(store, &mut cleared, after));
            updates.insert(
                store.clone(),
                Update {
                    live,
                    before: before.clone(),
                    cleared,
                    after: after.clone(),
                },
            );
        }
        ensure!(
            deltas.len() == 2 && !items::changes_totals(deltas.iter()),
            "invalid transfer balance"
        );
        custody::seal(&mut updates, token).await?;
        let next = budget.reserve(&updates, token).await?;
        {
            let rt = trace.lock();
            if rt.capture.failed
                || deltas.iter().any(|d| rt.tracker.unsampled(d))
                || !super::endpoint::same_session(server, &actor)
                || !super::endpoint::same_session(server, &target)
            {
                return Ok(None);
            }
            if updates.keys().any(|store| rt.store_busy(store)) {
                return Ok(None);
            }
        }
        let edit = Edit {
            id: 0,
            time: now(),
            player: actor.get_name(),
            uuid: self.actor.clone(),
            loc: self.loc.clone(),
            action: if self.ender {
                Action::Container
            } else {
                Action::Inventory
            },
            change: Change::Items(deltas),
            rolled_by: None,
        };
        *budget = next;
        Ok(Some((edit, updates)))
    }

    fn finish(self, trace: &Trace, server: &Server, outcome: &WriteOutcome) {
        let actor = uuid::parse(&self.actor)
            .and_then(|id| server.get_player_by_uuid(id))
            .filter(|p| p.as_entity().get_id() == self.actor_session);
        let kind = if self.ender { "ender" } else { "inventory" };
        trace.audit_record(
            actor.as_ref(),
            self.loc,
            Action::Manage,
            format!(
                "{} {kind} {} ({}) {}",
                outcome.audit_status(),
                self.name,
                self.target,
                self.operation
            ),
        );
        if let Some(player) = actor {
            let key = match outcome {
                WriteOutcome::Complete => "inventory.done",
                WriteOutcome::Conflict => "inventory.busy",
                WriteOutcome::Pending => "inventory.uncertain",
            };
            trace.tell(&player, key, &[("name", self.name)]);
        }
    }
}

impl Trace {
    pub(crate) fn submit_transfer(&self, request: Request) -> bool {
        let Ok(size) = serde_json::to_vec(&request.changes).map(|b| b.len()) else {
            return false;
        };
        let mut rt = self.lock();
        let group = &mut rt.transfers;
        if group.requests.len() >= LIMIT
            || size > MAX_BYTES - group.bytes
            || group
                .requests
                .iter()
                .any(|p| p.involves(&request.actor) || p.involves(&request.target))
        {
            return false;
        }
        if group.requests.is_empty() {
            let trace = self.clone();
            scheduler::schedule_delayed_task(1, move |server| async move {
                trace.run_transfers(&server).await;
            });
        }
        group.bytes += size;
        group.requests.push(request);
        true
    }

    async fn run_transfers(&self, server: &Server) {
        let (requests, start) = {
            let mut rt = self.lock();
            rt.transfers.bytes = 0;
            let requests = std::mem::take(&mut rt.transfers.requests);
            let start = !rt.applying && !rt.capture.failed;
            rt.applying |= start;
            (requests, start)
        };
        if !start {
            for r in requests {
                r.finish(self, server, &WriteOutcome::Conflict)
            }
            return;
        }
        let _guard = Applying(self);
        let blocked = self
            .lock()
            .db
            .transfer_conflicts(requests.iter().flat_map(|r| r.changes.iter().map(|c| &c.0)));
        let blocked = match blocked {
            Ok(ids) => ids,
            Err(error) => {
                warn(format!("transfer conflict check failed: {error:#}"));
                for r in requests {
                    r.finish(self, server, &WriteOutcome::Conflict);
                }
                return;
            }
        };
        let mut accepted = Vec::new();
        let mut edits = Vec::new();
        let mut tokens = Vec::new();
        let mut groups = Vec::new();
        let mut budget = Budget::new();
        for r in requests {
            if blocked.contains(&r.actor) || blocked.contains(&r.target) {
                r.finish(self, server, &WriteOutcome::Conflict);
                continue;
            }
            let token = crate::new_uuid();
            match r.prepare(self, server, &token, &mut budget).await {
                Ok(Some((edit, updates))) => {
                    self.lock().tracker.replay.extend(updates.keys().cloned());
                    edits.push(edit);
                    tokens.push(token);
                    groups.push(updates);
                    accepted.push(r);
                }
                result => {
                    if let Err(error) = result {
                        warn(format!("transfer validation failed: {error:#}"))
                    }
                    r.finish(self, server, &WriteOutcome::Conflict);
                }
            }
        }
        if accepted.is_empty() {
            return;
        }
        let outcome = match self.exchange_group(server, &groups, &edits, &tokens).await {
            Ok(()) => WriteOutcome::Complete,
            Err(error) => {
                warn(format!("transfer checkpoint interrupted: {error:#}"));
                self.lock()
                    .recover_later(groups.iter().flat_map(|g| g.keys()));
                WriteOutcome::Pending
            }
        };
        for (r, updates) in accepted.into_iter().zip(groups) {
            rebase(
                &mut self.lock(),
                updates,
                matches!(outcome, WriteOutcome::Complete),
            );
            r.finish(self, server, &outcome);
        }
    }

    async fn exchange_group(
        &self,
        server: &Server,
        groups: &[Updates],
        edits: &[Edit],
        tokens: &[String],
    ) -> Result<()> {
        let first = self.lock().db.stage_transfers(edits, tokens)?;
        let ids = (first..first + i64::try_from(edits.len())?).collect::<Vec<_>>();
        custody::exchange(
            self,
            server,
            groups,
            tokens,
            custody::Decision::Direct(&ids),
        )
        .await?;
        self.lock().db.confirm_transfers(&ids)
    }
}

impl Runtime {
    pub(super) fn recover_later<'a>(&mut self, stores: impl Iterator<Item = &'a Store>) {
        for id in stores.filter_map(custody::owner) {
            self.tracker.held.insert(id.into());
            self.tracker.check_login.insert(id.into());
        }
    }
}
