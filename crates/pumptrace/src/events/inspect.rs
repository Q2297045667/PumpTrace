use crate::{Trace, commands::permission, filter::Filter, player_id, warn, world_key};
use pumpkin_plugin_api::{
    BlockDirection, EventHandler, EventRef, Player, Server, World,
    common::{BlockPos, Hand},
    events::PlayerInteractEvent,
    events_wit::InteractAction,
};

// Cancel both hands, but only open a preview or print history once. The write
// consumes the event, so get the player handle again after the host accepts it.
pub(crate) fn consume_interaction(
    event: EventRef<'_, PlayerInteractEvent>,
    mut data: PlayerInteractEvent,
) -> Option<Player> {
    let main = data.hand == Hand::Right;
    data.cancelled = true;
    if let Err(err) = event.set(data) {
        warn(err);
        return None;
    }
    if !main {
        return None;
    }
    Some(event.get().ok()?.player)
}

fn inspect_in_place(world: &World, at: BlockPos) -> bool {
    let block = world.get_block_state(at);
    block.block_entity_type != u16::MAX
        || block
            .properties
            .iter()
            .any(|(key, _)| matches!(key.as_str(), "open" | "powered"))
}

impl EventHandler<PlayerInteractEvent> for Trace {
    async fn handle(&self, server: Server, event: EventRef<'_, PlayerInteractEvent>) {
        let Ok(e) = event.get() else { return };
        if e.cancelled || e.action == InteractAction::LeftClickAir {
            return;
        }
        let id = player_id(&e.player);
        let (inspecting, replaying) = {
            let rt = self.lock();
            (rt.inspectors.contains(&id), rt.tracker.replaying(&id, &[]))
        };
        // Using a held item can change the player's inventory without opening a menu.
        if replaying
            && matches!(
                e.action,
                InteractAction::RightClickBlock | InteractAction::RightClickAir
            )
        {
            let _ = consume_interaction(event, e);
            return;
        }
        let Some(at) = e.clicked_pos else { return };
        if !inspecting {
            if e.action == InteractAction::RightClickBlock
                && !self
                    .allow_direct_use(&server, &e.player, at, &e.block)
                    .await
            {
                let _ = consume_interaction(event, e);
            }
            return;
        }
        let mut xyz = [at.x, at.y, at.z];
        match e.action {
            InteractAction::LeftClickBlock => (),
            InteractAction::RightClickBlock if inspect_in_place(&e.player.get_world(), at) => (),
            InteractAction::RightClickBlock => match e.clicked_face {
                Some(BlockDirection::Down) => xyz[1] -= 1,
                Some(BlockDirection::Up) => xyz[1] += 1,
                Some(BlockDirection::North) => xyz[2] -= 1,
                Some(BlockDirection::South) => xyz[2] += 1,
                Some(BlockDirection::West) => xyz[0] -= 1,
                Some(BlockDirection::East) => xyz[0] += 1,
                None => (),
            },
            _ => return,
        }
        let Some(p) = consume_interaction(event, e) else {
            return;
        };
        let filter = Filter {
            world: Some(world_key(&p.get_world())),
            at: Some(xyz),
            inspect: true,
            sensitive: p.has_permission(permission("sensitive")).await,
            ..Filter::default()
        };
        if !p.has_permission(permission("inspect")).await {
            self.lock().inspectors.remove(&id);
            self.tell(&p, "denied", &[]);
            return;
        }
        if !self.lock().inspectors.contains(&id) {
            return;
        }
        let language = self.language(Some(&p));
        match language.history(&filter) {
            Ok(lines) => {
                for line in lines {
                    p.send_system_message(line, false);
                }
            }
            Err(error) => {
                warn(error);
                self.tell(&p, "error", &[]);
            }
        }
    }
}
