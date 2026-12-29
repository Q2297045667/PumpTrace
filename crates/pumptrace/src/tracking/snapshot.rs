use super::{Snapshot, containers::container, location};
use crate::{
    filter::Action,
    items, now, player_id,
    storage::{Change, Delta, Edit, Location, Store},
};
use anyhow::{Context as _, Result, ensure};
use pumpkin_plugin_api::{Player, World};

pub(super) async fn snapshot(
    world: &World,
    stores: &[Store],
    player: Option<(&Player, &str)>,
) -> Result<Snapshot> {
    let mut handles = Vec::new();
    if let Some((p, id)) = player {
        handles.push((Store::Player(id.into()), items::player(p)));
        handles.push((Store::Ender(id.into()), items::ender(p)));
    }
    for s in stores {
        if let Store::Container(loc, name) = s {
            handles.push((
                s.clone(),
                container(world, loc, name).context("container unavailable")?,
            ));
        }
    }
    let mut result = Snapshot::new();
    for (store, handle) in handles {
        result.insert(store, handle.encode().await?);
    }
    Ok(result)
}

pub(super) fn differences(before: Snapshot, after: &Snapshot) -> Result<Vec<Delta>> {
    let mut deltas = Vec::new();
    for (store, mut slots) in before {
        let current = after.get(&store).context("missing transfer endpoint")?;
        ensure!(current.len() == slots.len(), "inventory resized");
        deltas.extend(items::take_deltas(&store, &mut slots, current));
    }
    Ok(deltas)
}

impl crate::Runtime {
    pub(super) fn record_items(
        &mut self,
        player: Option<&Player>,
        deltas: Vec<Delta>,
        movement: Option<Action>,
        ground: Option<Location>,
    ) {
        if deltas.is_empty() {
            return;
        }
        if !self.clearing.is_empty() {
            self.clearing
                .retain(|_, preview| !deltas.iter().any(|delta| preview.changed(delta)));
        }
        let physical = ground.or_else(|| {
            deltas.iter().find_map(|d| match &d.store {
                Store::Container(loc, _) => Some(loc.clone()),
                _ => None,
            })
        });
        let (uuid, player, loc) = if let Some(p) = player {
            (
                player_id(p),
                p.get_name(),
                physical.unwrap_or_else(|| location(p)),
            )
        } else if let Some(loc) = physical {
            let actor = if movement == Some(Action::Merge) {
                "#merge"
            } else {
                "#hopper"
            };
            (String::new(), actor.to_owned(), loc)
        } else {
            return;
        };
        // A shared viewer must not claim a movement made by a hopper or another player.
        for (id, other) in &mut self.tracker.players {
            if id == &uuid || !(other.passive || other.dirty) {
                continue;
            }
            for d in &deltas {
                if let Store::Container(..) = d.store
                    && let Some(slot) = other
                        .before
                        .get_mut(&d.store)
                        .and_then(|slots| slots.get_mut(d.slot))
                    && *slot == d.before
                {
                    slot.clone_from(&d.after);
                }
            }
        }
        let action = if deltas.iter().any(|d| !matches!(d.store, Store::Player(_))) {
            Action::Container
        } else {
            Action::Inventory
        };
        self.capture.enqueue(Edit {
            id: 0,
            time: now(),
            player,
            uuid,
            loc,
            action: movement.unwrap_or(action),
            change: Change::Items(deltas),
            rolled_by: None,
        });
    }
}
