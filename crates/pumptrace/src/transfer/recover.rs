use super::{
    checkpoint::{Checkpoint, SNAPSHOT_BUDGET, Snapshot},
    custody,
    endpoint::same_session,
};
use crate::{
    Trace,
    items::{self, Slots, Stack},
    now,
    rollback::Applying,
    storage::{Hold, MAX_OWNERS, Store},
    warn,
};
use anyhow::{Result, ensure};
use pumpkin_plugin_api::{Player, Server, scheduler, uuid};

pub(super) fn reconcile(id: &str, hold: &Hold, ender: bool, slots: &mut Slots) -> Result<()> {
    for d in &hold.deltas {
        ensure!(
            custody::owner(&d.store) == Some(id),
            "wrong transfer participant"
        );
        if matches!(d.store, Store::Ender(_)) != ender {
            continue;
        }
        let Some(actual) = slots.get_mut(d.slot) else {
            anyhow::bail!("transfer slot unavailable")
        };
        let desired = hold.desired(d);
        ensure!(
            !desired.as_ref().is_some_and(Stack::is_receipt),
            "nested transfer receipt"
        );
        if actual == desired {
            continue;
        }
        ensure!(
            d.before != d.after
                && actual.as_ref() == Some(&Stack::receipt(&hold.token, id, d.slot, ender)),
            "transfer receipt mismatch"
        );
        actual.clone_from(desired);
    }
    Ok(())
}

struct Settlement {
    id: String,
    player: Player,
    hold: Hold,
    before: Snapshot,
    expected: Snapshot,
}

impl Settlement {
    async fn prepare(server: &Server, id: &str, player: Player, hold: Hold) -> Result<Self> {
        let before = Snapshot::read(&player, &hold.token, hold.delivering).await?;
        let expected = if let Some(data) = &hold.rescue {
            let backup: Snapshot = serde_json::from_str(data)?;
            backup.verify(id, &hold)?;
            ensure!(
                before.empty() || before == backup || before == backup.marker(id, &hold)?,
                "truncated player has conflicting items"
            );
            backup
        } else {
            let mut plan = before.clone();
            reconcile(id, &hold, false, &mut plan.inventory)?;
            reconcile(id, &hold, true, &mut plan.ender)?;
            plan
        };
        ensure!(expected.valid(), "invalid recovery inventory");
        if before != expected {
            ensure!(
                items::valid_player_slots(&before.inventory, &expected.inventory),
                "invalid recovery inventory"
            );
            items::validate(&before.inventory, &expected.inventory).await?;
            items::validate(&before.ender, &expected.ender).await?;
            ensure!(
                same_session(server, &player) && !items::busy(&player),
                "recovery session changed"
            );
        }
        Ok(Self {
            id: id.into(),
            hold,
            player,
            before,
            expected,
        })
    }

    fn needs_claim(&self) -> bool {
        self.hold.rescue.is_some() && self.before != self.expected
    }

    async fn restore(&self, server: &Server) -> Result<()> {
        let p = &self.player;
        ensure!(
            same_session(server, p) && !items::busy(p),
            "recovery session changed"
        );
        if self.needs_claim() {
            ensure!(
                Snapshot::read(p, &self.hold.token, self.hold.delivering).await? == self.before,
                "recovery receipt changed"
            );
        }
        if self.before.inventory != self.expected.inventory {
            items::write_player(p, &self.before.inventory, &self.expected.inventory).await?;
        }
        if self.before.ender != self.expected.ender {
            items::write_ender(p, &self.before.ender, &self.expected.ender).await?;
        }
        Ok(())
    }

    async fn mark(&mut self, server: &Server) -> Result<()> {
        ensure!(
            self.before.empty() && same_session(server, &self.player) && !items::busy(&self.player),
            "invalid repair session"
        );
        let marked = self.expected.marker(&self.id, &self.hold)?;
        items::write_player(&self.player, &self.before.inventory, &marked.inventory).await?;
        self.before = marked;
        Ok(())
    }

    async fn unchanged(&self, server: &Server) -> Result<bool> {
        let actual = Snapshot::read(&self.player, &self.hold.token, self.hold.delivering).await?;
        Ok(actual == self.expected && same_session(server, &self.player))
    }
}

const LOGIN_DELAY: u64 = 4;
const MAX_DELAY: u64 = 16;
const RETRY_DELAY: u64 = 100;

impl Trace {
    pub(super) fn recover_on_login(&self, id: &str) -> bool {
        let mut rt = self.lock();
        if !rt.tracker.held.contains(id) {
            return false;
        }
        if rt.transfers.waiting.is_empty() {
            self.schedule_recovery(0, 0);
        }
        rt.transfers.waiting.insert(id.into());
        true
    }

    // Save-all also rewrites unrelated players. While logins keep arriving
    // collect a wave, but never wait indefinitely for offline participants.
    fn schedule_recovery(&self, previous: usize, elapsed: u64) {
        let trace = self.clone();
        scheduler::schedule_delayed_task(LOGIN_DELAY, move |server| async move {
            let waiting = {
                let mut rt = trace.lock();
                let count = rt.transfers.waiting.len();
                if elapsed + LOGIN_DELAY < MAX_DELAY
                    && count > previous
                    && count < MAX_OWNERS.min(rt.tracker.held.len())
                {
                    trace.schedule_recovery(count, elapsed + LOGIN_DELAY);
                    return;
                }
                let ids = std::mem::take(&mut rt.transfers.waiting);
                if rt.applying || rt.capture.failed {
                    rt.tracker.check_login.extend(ids);
                    return;
                }
                rt.applying = true;
                ids
            };
            let _guard = Applying(&trace);
            let mut ids = waiting.into_iter();
            let wave = ids.by_ref().take(MAX_OWNERS).collect::<Vec<_>>();
            trace.lock().tracker.check_login.extend(ids);
            if let Err(error) = trace.recover_players(&server, &wave).await {
                warn(format!("transfer recovery delayed: {error:#}"));
                trace.retry_later(wave);
            }
        });
    }

    fn retry_later(&self, ids: Vec<String>) {
        let trace = self.clone();
        scheduler::schedule_delayed_task(RETRY_DELAY, move |_| async move {
            let mut rt = trace.lock();
            for id in ids {
                if rt.tracker.held.contains(&id) {
                    rt.tracker.check_login.insert(id);
                }
            }
        });
    }

    // Empty slots have no positive evidence after a crash. Persist a
    // witness-specific receipt first. A lost SQL reply then leaves either
    // a redeemable receipt or the exact delivered inventory, never a guess.
    async fn prepare_receipts(&self, server: &Server, plans: &mut Vec<Settlement>) -> Result<()> {
        let repairs = plans
            .iter()
            .filter(|s| s.needs_claim())
            .map(|s| (s.id.as_str(), &s.hold))
            .collect::<Vec<_>>();
        let spent = self.lock().db.spent_rescues(&repairs)?;
        plans.retain(|s| {
            if s.needs_claim() && s.before.empty() && spent.contains(&s.id) {
                warn(format!("missing spent recovery receipt for {}", s.id));
                return false;
            }
            true
        });
        if plans.iter().any(|s| s.needs_claim() && s.before.empty()) {
            let mut checkpoint = Checkpoint::new();
            for s in plans.iter_mut() {
                checkpoint.add(&s.id, s.expected.clone())?;
                if s.needs_claim() && s.before.empty() {
                    s.mark(server).await?;
                }
            }
            checkpoint.save(self, server).await?;
        }
        let mut requests = Vec::new();
        for s in plans.iter().filter(|s| s.needs_claim()) {
            ensure!(
                same_session(server, &s.player)
                    && s.before == s.expected.marker(&s.id, &s.hold)?
                    && Snapshot::read(&s.player, &s.hold.token, s.hold.delivering).await?
                        == s.before,
                "recovery receipt not saved"
            );
            if !spent.contains(&s.id) {
                requests.push((s.id.as_str(), &s.hold));
            }
        }
        if !requests.is_empty() {
            let grants = self.lock().db.claim_rescues(&requests, now())?;
            ensure!(
                grants.len() == requests.len(),
                "repair authorization changed"
            );
        }
        Ok(())
    }

    async fn recover_players(&self, server: &Server, wave: &[String]) -> Result<()> {
        let mut holds = self
            .lock()
            .db
            .held_many(&wave.iter().map(String::as_str).collect::<Vec<_>>())?;
        let mut finished = Vec::new();
        let mut retry = Vec::new();
        let mut plans = Vec::new();
        let mut remaining = SNAPSHOT_BUDGET;
        let mut checkpoint = Checkpoint::new();
        for id in wave {
            let Some(p) = uuid::parse(id).and_then(|u| server.get_player_by_uuid(u)) else {
                continue;
            };
            if !same_session(server, &p) || items::busy(&p) {
                retry.push(id.clone());
                continue;
            }
            let Some(hold) = holds.remove(id) else {
                finished.push(id.clone());
                continue;
            };
            match Settlement::prepare(server, id, p, hold).await {
                Ok(s) => {
                    let bytes = s.expected.bytes()?;
                    if bytes > SNAPSHOT_BUDGET {
                        warn(format!(
                            "oversized transfer backup for {id} requires review"
                        ));
                    } else if bytes > remaining {
                        retry.push(id.clone());
                    } else {
                        remaining -= bytes;
                        plans.push(s);
                    }
                }
                Err(error) => warn(format!("transfer for {id} requires review: {error:#}")),
            }
        }
        if plans.iter().any(Settlement::needs_claim) {
            self.prepare_receipts(server, &mut plans).await?;
        }
        let mut settlements = Vec::new();
        for s in plans {
            if let Err(error) = s.restore(server).await {
                warn(format!(
                    "transfer #{} recovery interrupted: {error:#}",
                    s.hold.edit
                ));
                retry.push(s.id);
                continue;
            }
            checkpoint.add(&s.id, s.expected.clone())?;
            settlements.push(s);
        }
        if !settlements.is_empty() {
            checkpoint.save(self, server).await?;
            let mut ready = Vec::new();
            for s in &settlements {
                if s.unchanged(server).await? {
                    ready.push((s.id.as_str(), &s.hold));
                    finished.push(s.id.clone());
                } else {
                    retry.push(s.id.clone());
                }
            }
            if !ready.is_empty() {
                self.lock().db.settle_holds(&ready)?;
            }
        }
        if !retry.is_empty() {
            self.retry_later(retry);
        }
        for id in finished {
            {
                let mut rt = self.lock();
                rt.tracker.held.remove(&id);
                rt.tracker.check_login.insert(id.clone());
            }
            if let Some(p) = uuid::parse(&id).and_then(|u| server.get_player_by_uuid(u)) {
                self.resume_tracking(&p).await;
            }
        }
        Ok(())
    }
}
