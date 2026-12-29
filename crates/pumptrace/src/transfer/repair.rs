//! Last resort for an operator-verified, truncated player file. Empty slots
//! alone cannot prove a loss. Recreate only the receipt, never grant directly.
use super::{Endpoint, endpoint::same_session};
use crate::{
    Trace,
    items::{self, Stack},
    now,
    rollback::Applying,
    storage::Hold,
    warn,
};
use anyhow::Result;
use pumpkin_plugin_api::Server;

impl Trace {
    pub(crate) async fn repair_receipt(
        &self,
        server: &Server,
        id: &str,
        token: Option<&str>,
    ) -> Result<Option<Hold>> {
        let hold = {
            let mut rt = self.lock();
            if rt.applying || rt.capture.failed || !rt.tracker.held.contains(id) {
                return Ok(None);
            }
            let Some(hold) = rt.db.repairable(id)? else {
                return Ok(None);
            };
            if token.is_some_and(|value| value != hold.token) {
                return Ok(None);
            }
            rt.applying = true;
            hold
        };
        let _guard = Applying(self);
        let Some(delta) = hold.single() else {
            return Ok(None);
        };
        let Some(live) = Endpoint::resolve(server, &delta.store, &Default::default()) else {
            return Ok(None);
        };
        let (Endpoint::Player(p) | Endpoint::Ender(p)) = &live else {
            return Ok(None);
        };
        let before = live.read().await?;
        // Truncation resets both personal stores. Refuse partial inventories.
        let other_is_ender = matches!(live, Endpoint::Player(_));
        if before.get(delta.slot) != Some(&None)
            || before.iter().any(Option::is_some)
            || items::personal(other_is_ender, p)
                .encode()
                .await?
                .iter()
                .any(Option::is_some)
            || !same_session(server, p)
            || items::busy(p)
        {
            return Ok(None);
        }
        if token.is_some() {
            let mut marked = before.clone();
            marked[delta.slot] = Some(Stack::receipt(&hold.token, id, delta.slot, !other_is_ender));
            self.lock().db.claim_repair(id, &hold, now())?;
            warn(format!(
                "console authorized receipt repair #{} for {id}",
                hold.edit
            ));
            self.lock().tracker.check_login.insert(id.to_owned());
            live.write(self, &before, &marked).await?;
        }
        Ok(Some(hold))
    }
}
