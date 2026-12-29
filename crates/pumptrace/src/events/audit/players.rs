use super::{describe, uuid_key};
use crate::{
    Trace,
    events::{QUEUE_LIMIT, block_location, namespaced},
    filter::Action,
    player_id,
    tracking::{location, location_at},
    warn,
};
use pumpkin_plugin_api::events_wit::{EntityInteractionAction, InteractAction};

impl Trace {
    pub(crate) fn last_username(&self, id: &str) -> Option<String> {
        let rt = self.lock();
        if let Some(e) = rt
            .capture
            .ready
            .iter()
            .rev()
            .find(|e| e.action == Action::Session && e.uuid == id)
        {
            return Some(e.player.clone());
        }
        match rt.db.last_username(id) {
            Ok(name) => name,
            Err(error) => {
                warn(format!("name lookup failed: {error}"));
                None
            }
        }
    }
}

const DETAIL_LIMIT: usize = 512;

pub(crate) fn line(input: &str) -> String {
    input
        .chars()
        .take(DETAIL_LIMIT)
        .map(|c| match c {
            '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

// Unknown plugin commands can take passwords, private messages, or nested commands.
// Preserve arguments only for public chat and simple built-in gameplay operations.
fn command(input: &str) -> Option<String> {
    let input = input.trim_start().trim_start_matches('/');
    let root = input.split_whitespace().next()?;
    if root.len() > 128
        || !root
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":._-".contains(&b))
    {
        return None;
    }
    let root = root.to_ascii_lowercase();
    if matches!(root.rsplit(':').next(), Some("pt" | "pumptrace")) {
        return None;
    }
    let args = input[root.len()..].trim();
    let name = root.strip_prefix("minecraft:").unwrap_or(&root);
    let public = matches!(name, "say" | "me");
    let simple = matches!(
        name,
        "gamemode"
            | "give"
            | "clear"
            | "kill"
            | "tp"
            | "teleport"
            | "spawnpoint"
            | "setworldspawn"
            | "setblock"
            | "fill"
            | "clone"
            | "summon"
            | "gamerule"
            | "time"
            | "weather"
            | "difficulty"
            | "effect"
            | "enchant"
            | "experience"
            | "xp"
    ) && args
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b" ._:@-+^~".contains(&b));
    Some(if args.is_empty() || !(public || simple) {
        format!("/{root}")
    } else {
        line(&format!("/{root} {args}"))
    })
}

listeners! {
    PlayerJoinEvent => |audit, _, e| {
        // Cancellation silences the announcement but the user still joins.
        let key = uuid_key(e.player.get_id());
        let runtime = e.player.as_entity().get_id();
        if audit.lock().sessions.insert(key, runtime) == Some(runtime) {
            return;
        }
        let loc = location(&e.player);
        let name = e.player.get_name();
        if let Some(old) = audit.trace.last_username(&player_id(&e.player)) && old != name {
            audit.trace.audit_record(Some(&e.player), loc.clone(), Action::Username, format!("{old} → {name}"));
        }
        audit.trace.audit_record(Some(&e.player), loc, Action::Session, "login".into());
    }
    PlayerLeaveEvent => |audit, _, e| {
        let key = uuid_key(e.player.get_id());
        let runtime = e.player.as_entity().get_id();
        {
            let mut state = audit.lock();
            if state.sessions.get(&key) != Some(&runtime) {
                return;
            }
            state.sessions.remove(&key);
        }
        audit.trace.audit_record(Some(&e.player), location(&e.player), Action::Session, "logout".into());
    }
    PlayerChatEvent => |audit, _, e| {
        if !e.cancelled && audit.trace.settings().config.log_chat && e.recipients.is_empty() && !e.message.trim_start().starts_with('/') {
            audit.trace.audit_record(Some(&e.player), location(&e.player), Action::Chat, line(&e.message));
        }
    }
    PlayerCommandPreprocessEvent => |audit, _, e| {
        if !e.cancelled && audit.trace.settings().config.log_commands && let Some(detail) = command(&e.command) {
            audit.trace.audit_record(Some(&e.player), location(&e.player), Action::Command, detail);
        }
    }
    SignChangeEvent => |audit, _, e| {
        if !e.cancelled && audit.trace.settings().config.log_signs && e.lines.len() == 4 {
            let side = if e.is_front_text { "front" } else { "back" };
            // Keep real line breaks distinct from any separator typed by the player.
            let lines = e.lines.iter().map(|s| line(s)).collect::<Vec<_>>();
            let detail = format!("{side}\n{}", lines.join("\n")).chars().take(DETAIL_LIMIT).collect();
            audit.trace.sign(&e.target_world, e.block_pos, &e.player, detail);
        }
    }
    PlayerInteractEvent => |audit, _, e| {
        if e.cancelled || e.action != InteractAction::RightClickBlock {
            return;
        }
        let Some(at) = e.clicked_pos else { return };
        let loc = block_location(&e.player.get_world(), at);
        let actor = e.player.as_entity().get_id();
        {
            let mut state = audit.lock();
            if state.blocks.len() >= QUEUE_LIMIT || !state.blocks.insert((actor, loc.clone())) {
                return;
            }
        }
        let block = namespaced(&e.block);
        audit.trace.audit_record(Some(&e.player), loc, Action::Interact, block);
    }
    PlayerInteractEntityEvent => |audit, server, e| {
        if e.cancelled || e.action == EntityInteractionAction::Attack {
            return;
        }
        let world = e.player.get_world();
        let Some(target) = world.get_entity_by_id(e.entity_id) else { return };
        let actor = e.player.as_entity().get_id();
        {
            let mut state = audit.lock();
            if state.entities.len() >= QUEUE_LIMIT || !state.entities.insert((actor, e.entity_id)) {
                return;
            }
        }
        audit.trace.audit_record(Some(&e.player), location_at(&world, target.get_position()), Action::Interact, describe(&server, &target));
    }
}

#[cfg(test)]
mod tests {
    use super::command;

    #[test]
    fn command_history_does_not_collect_credentials_or_confirmation_codes() {
        for input in [
            "/pt apply 01234567",
            "//PumpTrace:PT apply 01234567",
            "pumptrace help",
        ] {
            assert_eq!(command(input), None);
        }
        for (input, expected) in [
            (" /AUTH:Login secret", "/auth:login"),
            ("execute as Alex run login secret", "/execute"),
            ("give Alex diamond[custom_data={token:1}]", "/give"),
            ("msg Alex secret", "/msg"),
            ("give Alex diamond 7", "/give Alex diamond 7"),
        ] {
            assert_eq!(command(input).as_deref(), Some(expected));
        }
    }
}
