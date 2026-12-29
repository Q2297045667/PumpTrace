use super::Profile;
use crate::{
    Trace,
    commands::{edit_node, permission},
    filter::Action,
    items::Slots,
    player_id,
    tracking::location,
};
use anyhow::Result;
use pumpkin_plugin_api::Player;

impl Trace {
    pub(crate) fn queue_offline(
        &self,
        p: &Profile,
        ender: bool,
        after: &Slots,
        actor: &Player,
    ) -> Result<bool> {
        let id = player_id(actor);
        let name = actor.get_name();
        let queued = {
            let rt = self.lock();
            !rt.profile_pending(&p.id) && rt.db.schedule(p, ender, after, &name, &id)?
        };
        if queued {
            let op = if ender { "ender" } else { "inventory" };
            self.audit_record(
                Some(actor),
                location(actor),
                Action::Manage,
                format!("queued {op} {} ({})", p.name, p.id),
            );
        }
        Ok(queued)
    }

    pub(crate) async fn cancel_offline(
        &self,
        id: &str,
        ender: bool,
        actor: &Player,
    ) -> Result<bool> {
        let Some(i) = self.lock().db.intent(id)? else {
            return Ok(false);
        };
        if i.ender != ender {
            return Ok(false);
        }
        let edit = edit_node(ender);
        if (player_id(actor) != i.actor_id
            && !actor.has_permission(permission("openinv.override")).await)
            || !actor.has_permission(permission(edit)).await
        {
            return Ok(false);
        }
        let cancelled = self.lock().db.claim_intent(id, &i)?;
        if cancelled {
            self.audit_record(
                Some(actor),
                location(actor),
                Action::Manage,
                format!("cancelled offline {id}"),
            );
        }
        Ok(cancelled)
    }
}
