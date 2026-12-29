use super::Captured;
use crate::events::{loaded, pos};
use pumpkin_plugin_api::{BlockState, Inventory, World, block_entity::BlockEntityType};

fn inventory(world: &World, xyz: [i32; 3], writing: bool) -> Option<Inventory> {
    use BlockEntityType::*;
    if !loaded(world, xyz) {
        return None;
    }

    // Some WIT views (e.g. lectern) expose get_container but lack a live inventory.
    let handle = match world.get_block_entity(pos(xyz))? {
        ChestBlockEntity(e) if !writing || e.viewer_count() == 0 => e.get_container(),
        TrappedChestBlockEntity(e) if !writing || e.viewer_count() == 0 => e.get_container(),
        BarrelBlockEntity(e) if !writing || e.viewer_count() == 0 => e.get_container(),
        ShulkerBoxBlockEntity(e) if !writing || e.viewer_count() == 0 => e.get_container(),
        BlastingFurnaceBlockEntity(e) => e.get_container(),
        FurnaceBlockEntity(e) => e.get_container(),
        SmokerBlockEntity(e) => e.get_container(),
        BrewingStandBlockEntity(e) => e.get_container(),
        HopperBlockEntity(e) => e.get_container(),
        DispenserBlockEntity(e) => e.get_container(),
        DropperBlockEntity(e) => e.get_container(),
        CrafterBlockEntity(e) => e.get_container(),
        ChiseledBookshelfBlockEntity(e) => e.get_container(),
        ShelfBlockEntity(e) => e.get_container(),
        JukeboxBlockEntity(e) => e.get_container(),
        ContainerBlockEntity(e) => e,
        _ => return None,
    };
    Some(handle.get_inventory())
}

pub(crate) fn count_container(world: &World, xyz: [i32; 3], item: &str) -> u32 {
    inventory(world, xyz, false).map_or(0, |inv| inv.count_item(item))
}

pub fn container(world: &World, xyz: [i32; 3]) -> Option<Captured> {
    Some(Captured(inventory(world, xyz, false)?.get_all_items()))
}

pub(super) fn writable(world: &World, xyz: [i32; 3], name: Option<&str>) -> Option<Inventory> {
    let inv = inventory(world, xyz, true)?;
    let state = world.get_block_state(pos(xyz));
    if name.is_some_and(|name| name != state.block_name) || prop(&state, "open") == Some("true") {
        return None;
    }
    Some(inv)
}

pub fn container_busy(world: &World, xyz: [i32; 3]) -> bool {
    writable(world, xyz, None).is_none()
}

pub(crate) fn prop<'a>(state: &'a BlockState, key: &str) -> Option<&'a str> {
    state
        .properties
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn partner(state: &BlockState, [x, y, z]: [i32; 3]) -> Option<[i32; 3]> {
    let sign = match prop(state, "type")? {
        "left" => 1,
        "right" => -1,
        _ => return None,
    };
    let (dx, dz) = match prop(state, "facing")? {
        "north" => (sign, 0),
        "east" => (0, sign),
        "south" => (-sign, 0),
        "west" => (0, -sign),
        _ => return None,
    };
    Some([x.checked_add(dx)?, y, z.checked_add(dz)?])
}

/// Keep each physical half separate so clicking either side yields the same slot addresses.
pub fn containers(world: &World, xyz: [i32; 3]) -> Vec<[i32; 3]> {
    if inventory(world, xyz, false).is_none() {
        return Vec::new();
    }
    let state = world.get_block_state(pos(xyz));
    let Some(other) = partner(&state, xyz) else {
        return vec![xyz];
    };
    if inventory(world, other, false).is_none() {
        return Vec::new();
    }
    let second = world.get_block_state(pos(other));
    if state.block_name != second.block_name
        || prop(&state, "facing") != prop(&second, "facing")
        || partner(&second, other) != Some(xyz)
    {
        return Vec::new();
    }
    if prop(&state, "type") == Some("right") {
        vec![xyz, other]
    } else {
        vec![other, xyz]
    }
}
