use super::{Session, permission};
use crate::presentation::history::coords;
use crate::{
    events::{loaded, pos},
    unique_worlds, world_key, world_label,
};
use anyhow::Result;
use pumpkin_plugin_api::World;

fn landing(world: &World, origin: [i32; 3]) -> Option<[i32; 3]> {
    if !loaded(world, origin) {
        return None;
    }
    let border = world.get_world_border();
    for [dx, dz] in [[0, 0], [0, 1], [1, 0], [0, -1], [-1, 0]] {
        let x = origin[0].checked_add(dx)?;
        let z = origin[2].checked_add(dz)?;
        if !border.contains(f64::from(x) + 0.5, f64::from(z) + 0.5) {
            continue;
        }
        for dy in [0, 1, -1, 2, -2] {
            let y = origin[1].checked_add(dy)?;
            let below = [x, y.checked_sub(1)?, z];
            let feet = [x, y, z];
            let head = [x, y.checked_add(1)?, z];
            if !loaded(world, below) || !loaded(world, head) {
                continue;
            }
            let floor = world.get_block_state(pos(below));
            let name = floor
                .block_name
                .strip_prefix("minecraft:")
                .unwrap_or(&floor.block_name);
            if floor.up_side_solid
                && !floor.is_liquid
                && !matches!(
                    name,
                    "magma_block" | "campfire" | "soul_campfire" | "cactus" | "powder_snow"
                )
                && world.get_block_state(pos(feet)).is_air
                && world.get_block_state(pos(head)).is_air
            {
                return Some(feet);
            }
        }
    }
    None
}

impl Session<'_> {
    pub(super) async fn teleport(&self, input: &str) -> Result<i32> {
        let Some(player) = self.player.as_ref() else {
            return Ok(self.fail("player"));
        };
        let Some(id) = input
            .strip_prefix('#')
            .unwrap_or(input)
            .parse::<i64>()
            .ok()
            .filter(|&n| n > 0)
        else {
            return Ok(self.fail("teleport.usage"));
        };
        let loc = self.trace.lock().db.destination(id)?;
        let Some((loc, sensitive)) = loc else {
            return Ok(self.fail("empty"));
        };
        if sensitive && !self.sender.has_permission(permission("sensitive")).await {
            return Ok(self.fail("denied"));
        }
        let Some(world) = unique_worlds(self.server).remove(&loc.world) else {
            return Ok(self.fail("world"));
        };
        let Some([x, y, z]) = landing(&world, loc.xyz) else {
            return Ok(self.fail("teleport.unsafe"));
        };
        let destination = (f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5);
        if world_key(&player.get_world()) == loc.world {
            player.teleport(destination, None, None, world).await;
        } else {
            player
                .teleport_world(
                    world,
                    destination,
                    Some(player.get_yaw()),
                    Some(player.get_pitch()),
                )
                .await;
        }
        if world_key(&player.get_world()) != loc.world || player.get_position() != destination {
            return Ok(self.fail("teleport.unsafe"));
        }
        player.as_entity().set_fall_distance(0.);
        self.send(
            "teleport.done",
            &[
                ("id", id.to_string()),
                ("world", world_label(&loc.world).into()),
                ("pos", coords([x, y, z])),
            ],
        );
        Ok(1)
    }
}
