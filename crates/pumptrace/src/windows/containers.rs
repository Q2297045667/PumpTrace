use super::Listener;
use crate::{
    commands::permission,
    events::{loaded, pos},
    filter::Action,
    items, player_id,
    presentation::line,
    storage::Location,
    warn, world_key,
};
use pumpkin_plugin_api::{
    EntityType, EventHandler, EventRef, Server, World, events::PlayerInteractEvent,
    events_wit::InteractAction,
};

fn blocked(world: &World, [x, y, z]: [i32; 3]) -> bool {
    let Some(above) = y.checked_add(1) else {
        return true;
    };
    if above >= world.get_max_y() {
        return false;
    }
    if world.get_block_state(pos([x, above, z])).is_solid_block {
        return true;
    }
    // WIT does not expose the cat's sitting flag. Treat any cat on the lid as a blocker.
    let (x, y, z) = (f64::from(x), f64::from(above), f64::from(z));
    world
        .get_entities_in_box((x, y, z), (x + 1.0, y + 1.0, z + 1.0))
        .into_iter()
        .any(|e| matches!(e.get_type(), EntityType::Cat | EntityType::Ocelot))
}

impl EventHandler<PlayerInteractEvent> for Listener {
    async fn handle(&self, _: Server, event: EventRef<'_, PlayerInteractEvent>) {
        let Ok(e) = event.get() else { return };
        let Some(at) = e.clicked_pos else { return };
        if e.cancelled || e.action != InteractAction::RightClickBlock || e.player.is_sneaking() {
            return;
        }
        let id = player_id(&e.player);
        let mode = {
            let rt = self.0.lock();
            if rt.inspectors.contains(&id) {
                return;
            }
            let Some(mode) = rt.modes.get(&id) else {
                return;
            };
            if mode.entity != e.player.as_entity().get_id() || !(mode.silent || mode.any) {
                return;
            }
            *mode
        };
        let world = e.player.get_world();
        let xyz = [at.x, at.y, at.z];
        if !loaded(&world, xyz) {
            return;
        }
        let name = world.get_block_state(at).block_name;
        let block = name.strip_prefix("minecraft:").unwrap_or(&name);
        let ender = block == "ender_chest";
        let parts = if ender {
            vec![xyz]
        } else {
            items::containers(&world, xyz)
        };
        if parts.is_empty() {
            return;
        }
        let Some(p) = crate::events::consume_interaction(event, e) else {
            return;
        };
        let tell = |key| self.0.tell(&p, key, &[]);
        let any = mode.any && p.has_permission(permission("anycontainer")).await;
        if !(any || mode.silent && p.has_permission(permission("silentcontainer")).await) {
            self.0.lock().modes.remove(&id);
            tell("denied");
            return;
        }
        if !any
            && (matches!(block, "chest" | "trapped_chest" | "ender_chest")
                && parts.iter().any(|&xyz| blocked(&world, xyz))
                || block.ends_with("shulker_box"))
        {
            tell("inventory.blocked");
            return;
        }
        let mut slots = Vec::new();
        if ender
            && (!p.has_permission(permission("openender")).await
                || !p.has_permission(permission("openender.self")).await)
        {
            tell("denied");
            return;
        }
        for part in parts {
            let capture = if ender {
                Some(items::ender(&p))
            } else {
                items::container(&world, part)
            };
            let Some(capture) = capture else {
                tell("inventory.busy");
                return;
            };
            match capture.encode().await {
                Ok(stacks) => slots.extend(stacks),
                Err(err) => {
                    warn(err);
                    tell("error");
                    return;
                }
            }
        }
        let title = self.0.language(Some(&p)).block_label(&name);
        match self.0.preview_inventory(&p, line(&title), &slots).await {
            Ok(true) => self.0.audit_record(
                Some(&p),
                Location {
                    world: world_key(&world),
                    xyz,
                },
                Action::Manage,
                format!(
                    "{} {name}",
                    if any {
                        "anycontainer"
                    } else {
                        "silentcontainer"
                    }
                ),
            ),
            Ok(false) => tell("inventory.busy"),
            Err(err) => {
                warn(err);
                tell("error");
            }
        }
    }
}
