use super::unnamed;
use crate::{events::pos, items, storage::Content};
use pumpkin_plugin_api::{BlockState, World};
use valence_nbt::{List, Value};

pub(super) fn storage_block(block: &str, state: &BlockState) -> bool {
    match block {
        "minecraft:barrel" => items::prop(state, "open") == Some("false"),
        "minecraft:chest" | "minecraft:trapped_chest" => {
            items::prop(state, "type") == Some("single")
        }
        _ => false,
    }
}

pub(super) fn read(world: &World, xyz: [i32; 3], block: &str) -> Option<Box<[Content]>> {
    contents(block, xyz, world.get_block_entity_nbt(pos(xyz))?)
}

fn contents(block: &str, [x, y, z]: [i32; 3], mut data: Vec<u8>) -> Option<Box<[Content]>> {
    let root = unnamed(&mut data)?;
    // Never discard a custom name, lock, ungenerated loot, or plugin metadata.
    if root.len() != 5
        || !matches!(root.get("id"), Some(Value::String(name)) if name == block)
        || root.get("x") != Some(&Value::Int(x))
        || root.get("y") != Some(&Value::Int(y))
        || root.get("z") != Some(&Value::Int(z))
    {
        return None;
    }
    match root.get("Items")? {
        Value::List(List::End) => Some(Box::default()),
        Value::List(List::Compound(list)) => list
            .iter()
            .map(|item| {
                let (Value::Byte(slot), Value::String(name), Value::Int(count)) =
                    (item.get("Slot")?, item.get("id")?, item.get("count")?)
                else {
                    return None;
                };
                Some(Content {
                    slot: (*slot).try_into().ok()?,
                    name: name.clone(),
                    count: (*count).try_into().ok()?,
                })
            })
            .collect(),
        _ => None,
    }
}
