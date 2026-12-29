use super::{Access, Session, edit_node, permission, protected};
use crate::{
    items::{self, Slots},
    now, player_id,
    storage::Location,
    tracking::location,
};
use anyhow::Result;
use pumpkin_plugin_api::uuid;

pub(super) enum Contents {
    Inventory,
    EnderChest,
}

pub(super) enum Request {
    Open,
    Clear,
}

pub(super) struct Target {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) loc: Location,
    pub(super) ender: bool,
    pub(super) source: Source,
}

pub(super) enum Source {
    Online { entity: u32, slots: Slots },
    Offline(Box<crate::offline::Profile>),
}

impl Target {
    pub(super) fn slots(&self) -> &Slots {
        match &self.source {
            Source::Online { slots, .. } => slots,
            Source::Offline(profile) => profile.slots(self.ender),
        }
    }

    pub(super) fn entity(&self) -> Option<u32> {
        match self.source {
            Source::Online { entity, .. } => Some(entity),
            Source::Offline(_) => None,
        }
    }
}

impl Session<'_> {
    pub(super) async fn target(
        &self,
        input: &str,
        contents: Contents,
        request: Request,
    ) -> Result<i32> {
        let Some(viewer) = &self.player else {
            return Ok(self.fail("player"));
        };
        let ender = matches!(contents, Contents::EnderChest);
        let clear = matches!(request, Request::Clear);
        let args: Vec<_> = input.split_ascii_whitespace().collect();
        let Some(access) = Access::load(ender, viewer).await else {
            return Ok(self.fail("denied"));
        };
        let (name, args) = args
            .split_first()
            .map_or(("@s", &[][..]), |(name, rest)| (*name, rest));
        let edit = clear || !matches!(args, [] | ["list"]);

        if edit && !viewer.has_permission(permission(edit_node(ender))).await {
            return Ok(self.fail("denied"));
        }
        let online = if name == "@s" {
            self.server.get_player_by_uuid(viewer.get_id())
        } else if let Some(id) = uuid::parse(name) {
            self.server.get_player_by_uuid(id)
        } else {
            self.server.get_player_by_name(name)
        };
        let target = if let Some(p) = online {
            let id = player_id(&p);
            let loc = location(&p);
            if !access.allows(id == self.owner, &loc.world, protected(&p)) {
                return Ok(self.fail("denied"));
            }
            if edit && (items::busy(&p) || self.trace.offline_pending(&id)?) {
                return Ok(self.fail("inventory.busy"));
            }
            Target {
                id,
                name: p.get_name(),
                loc,
                ender,
                source: Source::Online {
                    entity: p.as_entity().get_id(),
                    slots: items::personal(ender, &p).encode().await?,
                },
            }
        } else {
            if name == "@s" || !viewer.has_permission(permission("openinv.offline")).await {
                return Ok(self.fail("inventory.unavailable"));
            }
            let Some(profile) = self.trace.offline(name)? else {
                return Ok(self.fail("inventory.unavailable"));
            };
            if !access.allows(profile.id == self.owner, &profile.world, profile.protected) {
                return Ok(self.fail("denied"));
            }
            if uuid::parse(&profile.id)
                .and_then(|id| self.server.get_player_by_uuid(id))
                .is_some()
            {
                return Ok(self.fail("inventory.busy"));
            }
            self.send(
                "inventory.offline",
                &[
                    ("name", profile.name.clone()),
                    ("age", now().saturating_sub(profile.time).max(0).to_string()),
                ],
            );
            if self.trace.offline_pending(&profile.id)? {
                self.send("inventory.waiting", &[]);
            }
            Target {
                id: profile.id.clone(),
                name: profile.name.clone(),
                loc: location(viewer),
                ender,
                source: Source::Offline(Box::new(profile)),
            }
        };
        if edit {
            return self.edit(viewer, target, clear, args).await;
        }

        self.display_slots(viewer, target, !args.is_empty()).await
    }
}
