//! No menu stack is ever written back. Edits start with fresh inventories.
use super::{
    Access, Session,
    movement::{Move, Operation},
    permission, protected,
    target::{Source, Target},
};
use crate::{
    filter::Action,
    items::{self, Slots, store},
    transfer::WriteOutcome,
};
use anyhow::Result;
use pumpkin_plugin_api::{Player, uuid};

const ARMOR_SLOTS: std::ops::Range<usize> = 36..40;

fn armor(before: &Slots, after: &Slots) -> bool {
    // The player inventory has four equipment slots immediately before off-hand.
    before.get(ARMOR_SLOTS) != after.get(ARMOR_SLOTS)
}

fn single_armor(slots: &Slots) -> bool {
    ARMOR_SLOTS
        .filter_map(|index| slots.get(index))
        .flatten()
        .all(|s| s.count == 1)
}

impl Session<'_> {
    pub(super) async fn edit(
        &self,
        actor: &Player,
        target: Target,
        clear: bool,
        args: &[&str],
    ) -> Result<i32> {
        if !clear && args == ["cancel"] {
            if target.entity().is_none()
                && self
                    .trace
                    .cancel_offline(&target.id, target.ender, actor)
                    .await?
            {
                self.send("inventory.cancelled", &[]);
                return Ok(1);
            }
            return Ok(self.fail("inventory.noqueue"));
        }
        if items::busy(actor) || (!target.ender && target.slots().get(items::CURSOR) != Some(&None))
        {
            return Ok(self.fail("inventory.busy"));
        }
        let mut after;
        let armor_changed;
        let mut actor_before = Vec::new();
        let mut actor_after = Vec::new();
        if clear {
            if !self.confirm_clear(&target, args) {
                return Ok(0);
            }
            after = vec![None; target.slots().len()];
            armor_changed = false;
        } else {
            let Some(change) = Move::parse(args) else {
                return Ok(self.fail("inventory.usage"));
            };
            if matches!(change.operation, Operation::Give | Operation::Take) {
                if target.entity().is_none() || (!target.ender && target.id == self.owner) {
                    return Ok(self.fail("inventory.transfer"));
                }
                if self.trace.offline_pending(&self.owner)? {
                    return Ok(self.fail("inventory.busy"));
                }
                actor_before = items::player(actor).encode().await?;
                actor_after.clone_from(&actor_before);
            }
            after = target.slots().clone();
            if !change.transfer(&mut after, &mut actor_after) {
                return Ok(self.fail("inventory.slot"));
            }
            armor_changed = armor(target.slots(), &after) || armor(&actor_before, &actor_after);
            if armor_changed && !actor.has_permission(permission("openinv.armor")).await {
                return Ok(self.fail("denied"));
            }
            if !single_armor(&after) || !single_armor(&actor_after) {
                return Ok(self.fail("inventory.slot"));
            }
        }
        if items::validate(target.slots(), &after).await.is_err()
            || items::validate(&actor_before, &actor_after).await.is_err()
        {
            return Ok(self.fail("inventory.slot"));
        }
        if self
            .server
            .get_player_by_uuid(actor.get_id())
            .is_none_or(|p| p.as_entity().get_id() != actor.as_entity().get_id())
        {
            return Ok(self.fail("inventory.busy"));
        }
        let (entity, slots) = match target.source {
            Source::Online { entity, slots } => (entity, slots),
            Source::Offline(profile) => {
                if uuid::parse(&target.id)
                    .and_then(|id| self.server.get_player_by_uuid(id))
                    .is_some()
                    || !self
                        .trace
                        .queue_offline(&profile, target.ender, &after, actor)?
                {
                    return Ok(self.fail("inventory.busy"));
                }
                self.send("inventory.queued", &[("name", target.name)]);
                return Ok(1);
            }
        };
        let Some(player) = uuid::parse(&target.id)
            .and_then(|id| self.server.get_player_by_uuid(id))
            .filter(|p| {
                p.as_entity().get_id() == entity
                    && crate::world_key(&p.get_world()) == target.loc.world
            })
        else {
            return Ok(self.fail("inventory.busy"));
        };
        if !Access::load(target.ender, actor)
            .await
            .is_some_and(|access| {
                access.allows(
                    target.id == self.owner,
                    &target.loc.world,
                    protected(&player),
                )
            })
        {
            return Ok(self.fail("denied"));
        }
        let mut changes = vec![(store(target.ender, &target.id), slots, after)];
        if !actor_before.is_empty() {
            changes.push((store(false, &self.owner), actor_before, actor_after));
        }
        if target.id != self.owner && changes.len() == 2 {
            let request = crate::transfer::Request {
                actor: self.owner.clone(),
                actor_session: actor.as_entity().get_id(),
                target: target.id,
                target_session: entity,
                name: target.name,
                loc: target.loc,
                ender: target.ender,
                armor: armor_changed,
                operation: args.join(" "),
                changes,
            };
            // Each participant receives a result only after both saves and the SQL commit.
            return Ok(if self.trace.submit_transfer(request) {
                1
            } else {
                self.fail("inventory.busy")
            });
        }
        let result = self
            .trace
            .edit_stores(
                self.server,
                changes,
                &actor.get_name(),
                &self.owner,
                target.loc.clone(),
            )
            .await?;
        let status = result.audit_status();
        let op = if clear {
            "clear".into()
        } else {
            args.join(" ")
        };
        let kind = if target.ender { "ender" } else { "inventory" };
        self.trace.audit_record(
            Some(actor),
            target.loc,
            Action::Manage,
            format!("{status} {kind} {} ({}) {op}", target.name, target.id),
        );
        Ok(match result {
            WriteOutcome::Conflict => self.fail("inventory.busy"),
            WriteOutcome::Pending => self.fail("inventory.uncertain"),
            WriteOutcome::Complete => {
                self.send("inventory.done", &[("name", target.name)]);
                1
            }
        })
    }
}
