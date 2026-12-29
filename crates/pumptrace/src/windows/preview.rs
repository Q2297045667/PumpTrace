use super::{Listener, Window};
use crate::{
    Trace,
    items::{self, Slots},
    player_id, warn,
};
use anyhow::Result;
use pumpkin_plugin_api::{
    EventHandler, EventRef, Player, Screen, Server, TextComponent,
    events::{InventoryClickEvent, InventoryCloseEvent},
    gui::Gui,
};

impl Trace {
    pub(crate) async fn preview_inventory(
        &self,
        viewer: &Player,
        title: TextComponent,
        slots: &Slots,
    ) -> Result<bool> {
        if items::busy(viewer) || viewer.as_bedrock().is_some() {
            return Ok(false);
        }
        let screen = match slots.len() {
            1..=9 => Screen::Generic9x1,
            10..=18 => Screen::Generic9x2,
            19..=27 => Screen::Generic9x3,
            28..=36 => Screen::Generic9x4,
            37..=45 => Screen::Generic9x5,
            46..=54 => Screen::Generic9x6,
            _ => return Ok(false),
        };
        let gui = Gui::new(screen, title);
        gui.set_allow_grab_items(false).await;
        gui.set_allow_put_items(false).await;
        let mut labels = Vec::with_capacity(slots.len());
        for (index, entry) in slots.iter().enumerate() {
            if let Some(stack) = entry {
                gui.set_item(index as u32, stack.checked().await?).await;
            }
            labels.push(entry.as_ref().map(|s| (s.name.clone(), s.count)));
        }
        if items::busy(viewer) {
            return Ok(false);
        }
        let id = player_id(viewer);
        let entity = viewer.as_entity().get_id();
        {
            let mut rt = self.lock();
            if rt.windows.get(&id).is_some_and(|w| w.entity == entity) {
                return Ok(false);
            }
            rt.windows.insert(
                id.clone(),
                Window {
                    entity,
                    screen,
                    labels,
                },
            );
        }
        viewer.open_gui(gui).await;
        if !viewer.has_open_inventory() {
            self.lock()
                .windows
                .retain(|who, w| who != &id || w.entity != entity);
            return Ok(false);
        }
        Ok(true)
    }
}

impl EventHandler<InventoryClickEvent> for Listener {
    async fn handle(&self, _: Server, event: EventRef<'_, InventoryClickEvent>) {
        let Ok(mut e) = event.get() else { return };
        let id = player_id(&e.player);
        let slot = e.raw_slot;
        let label = {
            let rt = self.0.lock();
            let Some(window) = rt.windows.get(&id) else {
                return;
            };
            if window.entity != e.player.as_entity().get_id() {
                return;
            }
            window.labels.get(slot as usize).cloned()
        };
        // Cancel clicks in both halves, including number keys, drags and outside drops.
        e.cancelled = true;
        if let Err(err) = event.set(e) {
            warn(err);
            return;
        }
        let Some(label) = label else { return };
        let Ok(e) = event.get() else { return };
        let language = self.0.language(Some(&e.player));
        let text = label.map_or_else(
            || "∅".to_owned(),
            |(name, count)| format!("{} ×{count}", language.material(&name)),
        );
        e.player.send_system_message(
            language.component(
                "inventory.slot_hint",
                &[("slot", slot.to_string()), ("item", text)],
            ),
            true,
        );
    }
}

impl EventHandler<InventoryCloseEvent> for Listener {
    async fn handle(&self, _: Server, event: EventRef<'_, InventoryCloseEvent>) {
        let Ok(e) = event.get() else { return };
        let id = player_id(&e.player);
        let mut rt = self.0.lock();
        if rt.windows.get(&id).is_some_and(|w| {
            w.entity == e.player.as_entity().get_id() && e.window_type.is_none_or(|s| s == w.screen)
        }) {
            rt.windows.remove(&id);
        }
    }
}
