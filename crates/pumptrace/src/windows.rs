//! Shared read-only screens and associated event subscriptions.
mod containers;
mod preview;
use crate::{Trace, player_id};
use pumpkin_plugin_api::{
    Context, EventHandler, EventPriority, EventRef, Screen, Server,
    events::{InventoryClickEvent, InventoryCloseEvent, PlayerInteractEvent, PlayerLeaveEvent},
};

pub(super) struct Window {
    pub(crate) entity: u32,
    pub(crate) screen: Screen,
    pub(crate) labels: Vec<Option<(String, u8)>>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Modes {
    pub(crate) entity: u32,
    pub(crate) silent: bool,
    pub(crate) any: bool,
}

#[derive(Clone)]
struct Listener(Trace);

pub(super) fn register(trace: &Trace, ctx: &Context) {
    let listener = Listener(trace.clone());
    ctx.register_event_handler::<InventoryClickEvent, _>(
        listener.clone(),
        EventPriority::Highest,
        true,
    );
    ctx.register_event_handler::<InventoryCloseEvent, _>(
        listener.clone(),
        EventPriority::Highest,
        true,
    );
    ctx.register_event_handler::<PlayerLeaveEvent, _>(
        listener.clone(),
        EventPriority::Highest,
        true,
    );
    ctx.register_event_handler::<PlayerInteractEvent, _>(listener, EventPriority::High, true);
}

impl EventHandler<PlayerLeaveEvent> for Listener {
    async fn handle(&self, _: Server, event: EventRef<'_, PlayerLeaveEvent>) {
        let Ok(e) = event.get() else { return };
        let id = player_id(&e.player);
        let entity = e.player.as_entity().get_id();
        let mut rt = self.0.lock();
        if rt.windows.get(&id).is_some_and(|w| w.entity == entity) {
            rt.windows.remove(&id);
        }
        if rt.modes.get(&id).is_some_and(|m| m.entity == entity) {
            rt.modes.remove(&id);
        }
        rt.clearing.remove(&id);
    }
}

impl Trace {
    pub(crate) async fn close_windows(&self, server: &Server) {
        let (scans, windows) = {
            let mut rt = self.lock();
            rt.modes.clear();
            rt.clearing.clear();
            (
                std::mem::take(&mut rt.scans),
                std::mem::take(&mut rt.windows),
            )
        };
        for task in scans.into_values() {
            pumpkin_plugin_api::scheduler::cancel_task(task);
        }
        for viewer in server.get_all_players() {
            if windows
                .get(&player_id(&viewer))
                .is_some_and(|w| w.entity == viewer.as_entity().get_id())
            {
                viewer.close_inventory().await;
            }
        }
    }
}
