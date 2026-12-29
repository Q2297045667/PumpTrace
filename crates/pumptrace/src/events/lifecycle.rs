use super::QUEUE_LIMIT;
use crate::{Trace, player_id, warn};
use pumpkin_plugin_api::{
    Context, EventHandler, EventKind, EventPriority, EventRef, Server,
    events::{
        BlockBreakEvent, BlockDropItemEvent, BlockPlaceEvent, ItemSpawnEvent, PlayerInteractEvent,
        PlayerLeaveEvent, ServerTickEndEvent,
    },
    scheduler,
};

impl Trace {
    pub(crate) fn listen<E: EventKind + 'static>(
        &self,
        ctx: &Context,
        priority: EventPriority,
        blocking: bool,
    ) where
        Self: EventHandler<E>,
    {
        ctx.register_event_handler::<E, _>(self.clone(), priority, blocking);
    }

    pub fn register_events(&self, ctx: &Context) {
        self.listen::<ItemSpawnEvent>(ctx, EventPriority::Highest, false);
        self.listen::<BlockDropItemEvent>(ctx, EventPriority::Highest, false);
        // Read-only notifications see the final cancellation decision before the world write.
        self.listen::<BlockPlaceEvent>(ctx, EventPriority::Highest, false);
        self.listen::<BlockBreakEvent>(ctx, EventPriority::Highest, false);
        self.listen::<ServerTickEndEvent>(ctx, EventPriority::Normal, false);
        self.listen::<PlayerInteractEvent>(ctx, EventPriority::Highest, true);
        self.listen::<PlayerLeaveEvent>(ctx, EventPriority::Normal, false);
    }

    async fn finish_tick(&self, server: &Server, shutdown: bool) {
        self.finish_pistons(server);
        self.settle_drops(server, None).await;
        self.expire_previews(server, shutdown);
        let mut rt = self.lock();
        rt.capture.item_spawns.retain(|_, spawn| spawn.wait());
        if !rt.capture.pending.is_empty() {
            rt.capture
                .verify_blocks(server, shutdown, self.settings().config.log_signs);
        }
        if rt.paused && rt.capture.backlog().0 >= QUEUE_LIMIT * 3 / 4 {
            rt.paused = false;
            warn("history queue filling, resumed writes");
        }
        if shutdown {
            if let Some(task) = rt.capture.task.take() {
                scheduler::cancel_task(task);
            }
            rt.save(true);
        } else if rt.capture.task.is_none()
            && (!rt.capture.ready.is_empty() || (!rt.paused && rt.capture.on_disk() > 0))
        {
            // Keep disk and network I/O outside the blocking tick event.
            let trace = self.clone();
            rt.capture.task = Some(scheduler::schedule_delayed_task(1, move |_| async move {
                let mut rt = trace.lock();
                rt.capture.task = None;
                rt.write_tick();
            }));
        }
    }

    pub async fn shutdown(&self, server: &Server) {
        self.finish_tick(server, true).await;
    }
}

impl EventHandler<ServerTickEndEvent> for Trace {
    async fn handle(&self, server: Server, event: EventRef<'_, ServerTickEndEvent>) {
        if let Ok(e) = event.get() {
            self.sample_items(&server, Some(e.tick)).await;
        }
        self.finish_tick(&server, false).await;
    }
}

impl EventHandler<PlayerLeaveEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, PlayerLeaveEvent>) {
        if let Ok(e) = event.get() {
            self.item_leave(&e.player).await;
            self.remember(&e.player).await;
            let uuid = player_id(&e.player);
            let mut rt = self.lock();
            if rt.repair.as_ref().is_some_and(|p| p.player == uuid) {
                rt.repair = None;
            }
            rt.inspectors.remove(&uuid);
            rt.searches.remove(&uuid);
            rt.plans.remove(&uuid);
        }
    }
}
