//! Command handlers share one authenticated session and one routing table.
mod admin;
mod apply;
pub(crate) mod clear;
mod display;
mod edit;
mod lookup;
mod movement;
mod permissions;
mod preview;
mod purge;
mod query;
pub(crate) mod recover;
mod registry;
mod rollback;
mod search;
mod target;
mod teleport;

use crate::{Trace, player_id, presentation, rollback::Skipped, warn};
use anyhow::Result;
pub(crate) use permissions::{Access, edit_node, permission, protected};
use pumpkin_plugin_api::{
    Player, Server,
    command::{Arg, CommandError, CommandSender, ConsumedArgs},
    commands::CommandHandler,
};
pub(crate) use query::Lookup;

#[derive(Clone)]
struct Route {
    trace: Trace,
    action: &'static str,
    arguments: registry::Arguments,
}

struct Session<'a> {
    action: &'static str,
    trace: &'a Trace,
    sender: &'a CommandSender,
    server: &'a Server,
    owner: String,
    visual: bool,
    examples: usize,
    player: Option<Player>,
}

impl CommandHandler for Route {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let player = sender.as_player();
        let mut session = Session {
            action: self.action,
            visual: false,
            examples: self.trace.settings().config.page_size,
            trace: &self.trace,
            sender: &sender,
            server: &server,
            owner: player
                .as_ref()
                .map(player_id)
                .unwrap_or_else(|| "console".into()),
            player,
        };
        if session.player.is_none() && !sender.is_console() {
            return Ok(session.fail("denied"));
        }
        if let Some(node) = permissions::required_permission(self.action)
            && !sender.has_permission(permission(node)).await
        {
            return Ok(session.fail("denied"));
        }
        let input = match args.get_value("args") {
            Arg::Simple(s) => s,
            _ => return Ok(session.fail("filter.invalid")),
        };
        if matches!(
            self.action,
            "rollback" | "restore" | "cancel" | "undo" | "purge"
        ) {
            let prior = self.trace.lock().plans.remove(&session.owner);
            if let Some(prior) = prior {
                prior.display(session.player.as_ref(), true);
            }
        }
        if matches!(self.action, "rollback" | "restore") {
            for term in input.split_whitespace() {
                match term {
                    "#preview" => session.visual = true,
                    "#silent" => session.examples = 0,
                    "#verbose" => session.examples = 20,
                    _ => {}
                }
            }
        }
        let input = input.trim();
        if self.arguments == registry::Arguments::Player {
            if matches!(input, "help" | "?") {
                session.send("inventory.help", &[]);
                return Ok(1);
            }
            if session.player.is_some() && input.len() > 256 {
                return Ok(session.fail("inventory.usage"));
            }
        }
        match registry::dispatch(&session, input).await {
            Ok(code) => Ok(code),
            Err(error) => {
                warn(format!("{} failed: {error:#}", self.action));
                Ok(session.fail("error"))
            }
        }
    }
}

impl Session<'_> {
    fn language(&self) -> presentation::Language<'_> {
        self.trace.language(self.player.as_ref())
    }

    fn send(&self, key: &str, args: &[(&str, String)]) {
        self.language().send(self.sender, key, args);
    }

    fn fail(&self, key: &str) -> i32 {
        self.language().error(self.sender, key);
        0
    }

    fn skips(&self, s: &Skipped) {
        if s.conflict + s.unloaded + s.unsupported > 0 {
            self.send(
                "skipped",
                &[
                    ("conflict", s.conflict.to_string()),
                    ("unloaded", s.unloaded.to_string()),
                    ("unsafe", s.unsupported.to_string()),
                ],
            );
        }
    }

    fn token(&self) -> (String, i64) {
        (
            format!("{:08x}", pumpkin_plugin_api::uuid::generate().low as u32),
            self.trace.settings().config.preview_seconds,
        )
    }
}
