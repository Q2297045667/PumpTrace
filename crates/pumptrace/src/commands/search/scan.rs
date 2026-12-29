use super::{Kind, Scope, Search};
use crate::{
    Trace,
    commands::{Access, permission, protected},
    items, player_id, world_key,
};
use pumpkin_plugin_api::{Player, Server};

const PLAYERS_PER_TICK: usize = 8;
const CELLS_PER_TICK: usize = 128;

impl Search {
    pub(super) async fn run(
        &mut self,
        trace: &Trace,
        server: &Server,
        viewer: &Player,
    ) -> anyhow::Result<bool> {
        let world = viewer.get_world();
        let tell = |key| trace.tell(viewer, key, &[]);
        if world_key(&world) != self.origin.world
            || !viewer.has_permission(permission(self.command)).await
        {
            tell("denied");
            return Ok(false);
        }
        let id = self.item.strip_prefix("minecraft:").unwrap_or(&self.item);
        let total = match &self.scope {
            Scope::Containers(radius) => {
                let (total, cells) = cells(self.origin.xyz, *radius, self.index);
                for at in cells {
                    self.index += 1;
                    let count = items::count_container(&world, at, id);
                    if count > 0 {
                        self.results.record(count, || format!("{at:?}"));
                    }
                }
                total
            }
            Scope::Players(players) => {
                let ender = self.kind == Kind::EnderChest;
                let enchanted = self.kind == Kind::Enchantment;
                let Some(access) = Access::load(ender, viewer).await else {
                    tell("denied");
                    return Ok(false);
                };
                let batch = if enchanted { 1 } else { PLAYERS_PER_TICK };
                for &uuid in players.iter().skip(self.index).take(batch) {
                    self.index += 1;
                    let Some(target) = server.get_player_by_uuid(uuid) else {
                        continue;
                    };
                    if !access.allows(
                        player_id(&target) == self.viewer,
                        &world_key(&target.get_world()),
                        protected(&target),
                    ) {
                        continue;
                    }
                    let count = if enchanted {
                        enchantment_level(&target, &self.item).await?
                    } else if ender {
                        target.get_ender_chest().count_item(id)
                    } else {
                        inventory_count(&target, id, &self.item).await
                    };
                    if count >= self.minimum {
                        self.results.record(count, || target.get_name());
                    }
                }
                players.len()
            }
        };
        if self.index < total {
            return Ok(true);
        }
        self.send_results(trace, viewer);
        Ok(false)
    }
}

fn cells(origin: [i32; 3], radius: usize, start: usize) -> (usize, impl Iterator<Item = [i32; 3]>) {
    let side = 2 * radius + 1;
    let total = side.pow(3);
    let [x, y, z] = origin.map(|n| n.saturating_sub(radius as i32));

    let cells = (start..total.min(start + CELLS_PER_TICK)).map(move |i| {
        [
            x.saturating_add((i % side) as i32),
            y.saturating_add((i / side % side) as i32),
            z.saturating_add((i / side / side) as i32),
        ]
    });
    (total, cells)
}

async fn enchantment_level(target: &Player, item: &str) -> anyhow::Result<u32> {
    let key = (item != "*").then_some(item);
    Ok(items::player(target)
        .encode()
        .await?
        .into_iter()
        .take(items::CURSOR)
        .flatten()
        .map(|s| s.enchant_level(key))
        .max()
        .unwrap_or_default())
}

async fn inventory_count(target: &Player, id: &str, item: &str) -> u32 {
    let inv = target.get_inventory();
    let mut total = inv.as_inventory().count_item(id);
    for stack in inv
        .get_armor_contents()
        .into_iter()
        .chain([inv.get_off_hand()])
        .flatten()
    {
        let key = stack.get_registry_key().await;
        if key == id || key == item {
            total += u32::from(stack.get_count().await);
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::{cells, items};
    use std::collections::HashSet;

    #[test]
    fn resumed_scan_covers_every_cell_once_including_the_last_partial_tick() {
        let mut seen = HashSet::new();
        let mut start = 0;
        while start < 343 {
            let (total, batch) = cells([-3, 64, 7], 3, start);
            assert_eq!(total, 343);
            let count = seen.len();
            for [x, y, z] in batch {
                assert!((-6..=0).contains(&x));
                assert!((61..=67).contains(&y));
                assert!((4..=10).contains(&z));
                assert!(seen.insert([x, y, z]));
            }
            assert!(seen.len() > count);
            start = seen.len();
        }
        assert_eq!(seen.len(), 343);
    }

    #[test]
    fn search_uses_both_book_and_equipment_enchantments() -> anyhow::Result<()> {
        let stack: items::Stack = serde_json::from_str(
            r#"{
            "name":"minecraft:enchanted_book", "count":1,
            "components":{
                "minecraft:stored_enchantments":{"Compound":{"minecraft:sharpness":{"Int":5}}},
                "minecraft:enchantments":{"Compound":{"minecraft:mending":{"Int":1}}}
            }
        }"#,
        )?;
        assert_eq!(stack.enchant_level(None), 5);
        assert_eq!(stack.enchant_level(Some("minecraft:sharpness")), 5);
        assert_eq!(stack.enchant_level(Some("minecraft:mending")), 1);
        assert_eq!(stack.enchant_level(Some("other:mending")), 0);
        Ok(())
    }
}
