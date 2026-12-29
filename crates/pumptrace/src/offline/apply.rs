use crate::{
    Trace,
    commands::protected,
    filter::Action,
    items, now, player_id,
    storage::{Change, Edit},
    tracking::location,
    transfer::WriteOutcome,
    warn,
};
use anyhow::Result;
use pumpkin_plugin_api::{Player, Server};

impl Trace {
    pub(crate) async fn apply_offline(&self, server: &Server, p: &Player) -> Result<()> {
        let id = player_id(p);
        let (intent, profile) = {
            let mut rt = self.lock();
            let Some(i) = rt.db.intent(&id)? else {
                return Ok(());
            };
            if rt.applying || items::dead(p) {
                rt.tracker.check_login.insert(id);
                return Ok(());
            }
            let profile = rt.db.profile(&id)?;
            // Claim durably before the first world write. A failed acknowledgement
            // must not trigger a second debit or credit at the next login.
            if !rt.db.claim_intent(&id, &i)? {
                return Ok(());
            }
            (i, profile)
        };
        let loc = location(p);
        let kind = if intent.ender { "ender" } else { "inventory" };
        let result = if let Some(profile) = profile
            && profile.revision == intent.revision
            && profile.name == p.get_name()
            && profile.world == loc.world
            && (!protected(p) || profile.protected)
            && profile.allows(intent.ender, &intent.desired)
        {
            let before = if intent.ender {
                profile.ender
            } else {
                profile.inventory
            };
            self.edit_stores(
                server,
                vec![(items::store(intent.ender, &id), before, intent.desired)],
                &intent.actor,
                &intent.actor_id,
                loc.clone(),
            )
            .await
        } else {
            Ok(WriteOutcome::Conflict)
        };
        let status = result
            .as_ref()
            .map_or("uncertain", WriteOutcome::audit_status);
        self.lock().capture.enqueue(Edit {
            id: 0,
            time: now(),
            player: intent.actor,
            uuid: intent.actor_id,
            loc,
            action: Action::Manage,
            change: Change::Audit(format!("{status} offline {kind} {} ({id})", p.get_name())),
            rolled_by: None,
        });
        if !matches!(result, Ok(WriteOutcome::Complete)) {
            warn(format!("offline {kind} edit for {id}: {status}"));
        }
        result.map(|_| ())
    }
}
