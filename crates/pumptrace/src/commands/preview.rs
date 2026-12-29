use super::{Session, permission};
use crate::presentation::history::{coords, short};
use crate::{
    filter::Action,
    now, presentation,
    rollback::{Plan, Targets},
    storage::{Change, Edit},
    transfer::{Transfer, owner},
    world_label,
};
use anyhow::Result;
use pumpkin_plugin_api::uuid;
use std::collections::BTreeMap;

impl Session<'_> {
    pub(super) async fn preview(&self, rows: Vec<Edit>, source: Option<i64>) -> Result<i32> {
        let config = &self.trace.settings().config;
        if rows.len() > config.max_edits {
            self.send("limit", &[("max", config.max_edits.to_string())]);
            return Ok(0);
        }
        if rows.is_empty() {
            return Ok(self.fail("empty"));
        }
        let signs = rows.iter().any(|e| {
            e.action == Action::Sign
                || matches!(&e.change, Change::Block { before, after, .. }
                    if before.sign.is_some() || after.sign.is_some())
        });
        if signs && !self.sender.has_permission(permission("sensitive")).await {
            return Ok(self.fail("denied"));
        }
        let action = if source.is_some() {
            "restore"
        } else {
            "rollback"
        };
        let targets = if rows[0].action.items() {
            let count = rows.len();
            let actor = rows[0].player.clone();
            let Some(transfer) = Transfer::new(rows, source.is_some()) else {
                return Ok(self.fail("items.conflict"));
            };
            let offline = transfer.offline(self.server);
            if let Some(id) = &offline {
                if !transfer.can_queue(self.trace, source, id)? {
                    return Ok(self.fail("items.conflict"));
                }
            } else if !transfer
                .eligible(self.trace, self.server, source, None)
                .await?
            {
                return Ok(self.fail("items.conflict"));
            }
            // The edit actor can be an administrator moving someone else's items.
            let mut owners = BTreeMap::new();
            for id in transfer.slots.keys().filter_map(|(store, _)| owner(store)) {
                owners.entry(id).or_insert_with(|| {
                    uuid::parse(id)
                        .and_then(|uuid| self.server.get_player_by_uuid(uuid))
                        .map(|p| p.get_name())
                        .or_else(|| self.trace.last_username(id))
                        .unwrap_or_else(|| id.to_owned())
                });
            }
            let language = self.language();
            if let Some(id) = &offline {
                let name = owners.get(id.as_str()).unwrap_or(id);
                language.send(self.sender, "queue.preview", &[("player", name.clone())]);
            }
            let name = if owners.is_empty() {
                actor
            } else {
                owners
                    .values()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            language.send(
                self.sender,
                "items.preview",
                &[
                    ("action", language.text(action, &[])),
                    ("player", name),
                    ("count", count.to_string()),
                    ("slots", transfer.slots.len().to_string()),
                ],
            );
            if transfer.changes_totals() {
                self.send("items.external", &[]);
            }
            for (d, _) in transfer.slots.values().take(self.examples) {
                let mut line = language.slot_text(d);
                if owners.len() > 1
                    && let Some(name) = owner(&d.store).and_then(|id| owners.get(id))
                {
                    line = format!("{name} · {line}");
                }
                self.sender.send_message(presentation::line(&line));
            }
            if let Some(id) = offline {
                Targets::Queue(transfer, id)
            } else {
                Targets::Items(transfer)
            }
        } else {
            let (targets, skipped) = self.trace.preview(self.server, rows, source).await?;
            self.skips(&skipped);
            if targets.is_empty() {
                return Ok(self.fail("empty"));
            }
            let count: usize = targets.iter().map(|t| t.ids.len()).sum();
            let language = self.language();
            language.send(
                self.sender,
                "preview",
                &[
                    ("action", language.text(action, &[])),
                    ("count", count.to_string()),
                    ("positions", targets.len().to_string()),
                ],
            );
            let drops: usize = targets.iter().map(|t| t.drops.slots.len()).sum();
            if drops > 0 {
                self.send(
                    if source.is_some() {
                        "loot.spawn"
                    } else {
                        "loot.collect"
                    },
                    &[("count", drops.to_string())],
                );
            }
            for t in targets.iter().take(self.examples) {
                self.sender.send_message(presentation::line(&format!(
                    "{} [{}] · {} → {}",
                    world_label(&t.loc.world),
                    coords(t.loc.xyz),
                    t.from
                        .sign_text()
                        .unwrap_or_else(|| short(&language, &t.from)),
                    t.to.sign_text().unwrap_or_else(|| short(&language, &t.to))
                )));
                for (d, _) in t.drops.slots.values().take(self.examples.min(3)) {
                    self.sender
                        .send_message(presentation::line(&language.slot_text(d)));
                }
            }
            Targets::Blocks(targets)
        };
        Ok(self.offer(targets, source))
    }

    pub(super) fn offer(&self, targets: Targets, source: Option<i64>) -> i32 {
        let (token, seconds) = self.token();
        let expires = now() + seconds;
        let plan = Plan {
            visual: self.visual,
            token: token.clone(),
            expires,
            source,
            targets,
        };
        plan.display(self.player.as_ref(), false);
        self.trace.lock().plans.insert(self.owner.clone(), plan);
        self.send(
            "confirm",
            &[("seconds", seconds.to_string()), ("token", token)],
        );
        1
    }
}
