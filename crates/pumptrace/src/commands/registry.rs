use super::permissions::{EXTRA_PERMISSIONS, register_permission, required_permission};
use super::{
    Route, Session, Trace, permission,
    query::Query,
    search::Kind as SearchKind,
    target::{Contents, Request},
};
use anyhow::Result;
use pumpkin_plugin_api::{
    Context,
    command::{ArgumentType, Command, CommandNode, StringType},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Arguments {
    None,
    Text,
    Player,
}

// Generate both the literal/alias registry and the handler selection from each entry.
macro_rules! routes {
    ($session:ident, $input:ident; $($args:ident $name:literal $(| $alias:literal)* => $run:expr,)+) => {
        const COMMANDS: &[(&str, &[&str], Arguments)] = &[
            $(($name, &[$($alias),*], Arguments::$args),)+
        ];

        pub(super) async fn dispatch($session: &Session<'_>, $input: &str) -> Result<i32> {
            let action = $session.action;
            match action {
                $($name => $run,)+
                _ => anyhow::bail!("unregistered command {action}"),
            }
        }
    };
}

routes! { s, input;
    None "help" => Ok(s.help()),
    None "status" | "stats" | "version" => s.status(),
    None "inspect" | "i" | "inspector" => Ok(s.inspect()),
    Text "lookup" | "l" => s.lookup(Query::Lookup, input).await,
    Text "rollback" | "rb" | "ro" => s.filtered_preview(input, Query::Rollback).await,
    Text "restore" | "rs" | "re" => s.restore(input).await,
    Text "apply" => s.confirm(input).await,
    None "cancel" => Ok(s.cancel()),
    None "batches" => s.batches(),
    Text "near" => s.lookup(Query::Near, input).await,
    Text "page" | "pg" => s.page(input).await,
    None "undo" => s.undo().await,
    Text "teleport" | "tp" => s.teleport(input).await,
    Text "purge" => s.purge(input),
    Text "consumer" => Ok(s.consumer(input)),
    Text "recover" => s.recover(input).await,
    None "reload" => Ok(s.reload()),
    Player "openinv" | "oi" => s.target(input, Contents::Inventory, Request::Open).await,
    Player "openender" | "oe" => s.target(input, Contents::EnderChest, Request::Open).await,
    Player "clearinv" => s.target(input, Contents::Inventory, Request::Clear).await,
    Player "clearender" => s.target(input, Contents::EnderChest, Request::Clear).await,
    Player "searchinv" | "si" => Ok(s.search(SearchKind::Inventory, input)),
    Player "searchender" | "se" => Ok(s.search(SearchKind::EnderChest, input)),
    Player "searchenchant" | "searchenchants" => Ok(s.search(SearchKind::Enchantment, input)),
    Player "searchcontainer" | "searchchest" => Ok(s.search(SearchKind::Container, input)),
    Player "silentcontainer" | "sc" | "silentchest" => Ok(s.container_mode(input, |modes| &mut modes.silent)),
    Player "anycontainer" | "ac" | "anychest" => Ok(s.container_mode(input, |modes| &mut modes.any)),
}

impl Trace {
    pub async fn register_commands(&self, ctx: &Context) -> pumpkin_plugin_api::Result<()> {
        let mut command = Command::new(
            &["pt".into(), "pumptrace".into()],
            &self.language(None).text("command.description", &[]),
        )
        .execute(Route {
            trace: self.clone(),
            action: "help",
            arguments: Arguments::None,
        });

        for &(action, aliases, arguments) in COMMANDS {
            if required_permission(action) == Some(action) {
                register_permission(ctx, action)?;
            }
            let route = Route {
                trace: self.clone(),
                action,
                arguments,
            };
            for name in std::iter::once(action).chain(aliases.iter().copied()) {
                let mut literal = CommandNode::literal(name).execute(route.clone());
                if arguments != Arguments::None {
                    literal = literal.then(
                        CommandNode::argument("args", &ArgumentType::String(StringType::Greedy))
                            .execute(route.clone()),
                    );
                }
                command = command.then(literal);
            }
        }
        for &action in EXTRA_PERMISSIONS {
            register_permission(ctx, action)?;
        }
        ctx.register_command(command, permission("help")).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn aliases_cannot_shadow_commands_or_dangle_permissions() {
        let mut names = HashSet::new();
        for &(action, aliases, _) in COMMANDS {
            for name in std::iter::once(action).chain(aliases.iter().copied()) {
                assert!(names.insert(name), "duplicate command {name}");
            }
            if let Some(node) = required_permission(action) {
                assert!(
                    COMMANDS.iter().any(
                        |(name, _, _)| *name == node && required_permission(name) == Some(node)
                    )
                );
            }
        }
    }
}
