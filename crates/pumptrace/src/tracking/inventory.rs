use super::{Boundary, containers::physical, movement::Movement};
use crate::{Trace, player_id, storage::Location, warn, world_key};
use pumpkin_plugin_api::{
    EventHandler, EventRef, Player, Server,
    common::ClickType,
    events::{
        InventoryClickEvent, InventoryCloseEvent, InventoryOpenEvent, PlayerDeathEvent,
        PlayerDropItemEvent, PlayerJoinEvent, PlayerSwapHandsEvent,
    },
};

impl Trace {
    pub(crate) async fn resume_tracking(&self, p: &Player) {
        self.sample_player(p, Boundary::Flush).await;
    }

    pub async fn item_leave(&self, p: &Player) {
        self.sample_player(p, Boundary::Flush).await;
        self.lock().tracker.players.remove(&player_id(p));
    }
}

impl EventHandler<PlayerJoinEvent> for Trace {
    async fn handle(&self, server: Server, event: EventRef<'_, PlayerJoinEvent>) {
        // Cancellation only hides the announcement, not the login.
        if let Ok(e) = event.get() {
            self.lock().tracker.players.remove(&player_id(&e.player));
            if let Err(error) = self.process_queue(&server, &e.player).await {
                warn(format!("offline replay failed: {error:#}"));
            }
            self.resume_tracking(&e.player).await;
        }
    }
}

impl EventHandler<InventoryOpenEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, InventoryOpenEvent>) {
        if let Ok(mut e) = event.get()
            && !e.cancelled
        {
            let view = e
                .block_pos
                .map(|at| physical(&e.target_world, at))
                .unwrap_or_default();
            if self.lock().tracker.replaying(&player_id(&e.player), &view) {
                cancel!(event, e);
                return;
            }
            let passive = !view.is_empty() && e.player.as_bedrock().is_some();
            {
                let mut rt = self.lock();
                let watch = rt.tracker.players.entry(player_id(&e.player)).or_default();
                watch.view = view;
                watch.passive = passive;
            }
            self.sample_player(&e.player, Boundary::Flush).await;
        }
    }
}

impl EventHandler<InventoryClickEvent> for Trace {
    async fn handle(&self, server: Server, event: EventRef<'_, InventoryClickEvent>) {
        if let Ok(mut e) = event.get()
            && !e.cancelled
        {
            let id = player_id(&e.player);
            let view = self
                .lock()
                .tracker
                .players
                .get(&id)
                .map(|w| w.view.clone())
                .unwrap_or_default();
            if !self.track_click(&server, &e.player, &view).await {
                cancel!(event, e);
                return;
            }
            // Negative slots also start and finish drag distribution. Actual cursor
            // throws are identified by the item spawn at the player's position.
            if matches!(e.click_type, ClickType::Drop | ClickType::ControlDrop) {
                self.mark_movement(&e.player, Movement::drop(&e.player, None));
            }
        }
    }
}

impl EventHandler<InventoryCloseEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, InventoryCloseEvent>) {
        if let Ok(e) = event.get() {
            if let Some(watch) = self.lock().tracker.players.get_mut(&player_id(&e.player)) {
                watch.view.clear();
                watch.passive = false;
            }
            self.sample_player(&e.player, Boundary::Flush).await;
        }
    }
}

impl Trace {
    async fn before_hand_action(&self, player: &Player) -> bool {
        if self.lock().tracker.replaying(&player_id(player), &[]) {
            return false;
        }
        // Two swaps between ambient polls would otherwise cancel each other out.
        self.sample_player(player, Boundary::Click(&[])).await;
        true
    }
}

impl EventHandler<PlayerSwapHandsEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, PlayerSwapHandsEvent>) {
        if let Ok(mut e) = event.get()
            && !e.cancelled
            && !self.before_hand_action(&e.player).await
        {
            cancel!(event, e);
        }
    }
}

impl EventHandler<PlayerDropItemEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, PlayerDropItemEvent>) {
        if let Ok(mut e) = event.get()
            && !e.cancelled
        {
            if !self.before_hand_action(&e.player).await {
                cancel!(event, e);
                return;
            }
            self.mark_movement(
                &e.player,
                Movement::drop(&e.player, Some((e.item_name, e.count))),
            );
        }
    }
}

impl EventHandler<PlayerDeathEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, PlayerDeathEvent>) {
        if let Ok(e) = event.get()
            && !e.cancelled
        {
            // Pumpkin's death hook precedes handle_killed, which rounds to the drop
            // block and consults the world's keepInventory rule when clearing slots.
            self.sample_player(&e.player, Boundary::Flush).await;
            let (x, y, z) = e.player.get_position();
            let loc = Location {
                world: world_key(&e.player.get_world()),
                xyz: [x, y, z].map(|v| v.round() as i32),
            };
            self.mark_movement(
                &e.player,
                Movement::Death {
                    loc,
                    settling: true,
                    spawns: vec![],
                },
            );
        }
    }
}
