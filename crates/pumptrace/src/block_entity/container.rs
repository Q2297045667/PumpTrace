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

#[cfg(test)]
mod tests {
    use super::*;
    use valence_nbt::{Compound, to_binary};

    #[test]
    fn only_plain_empty_storage_at_its_own_position_can_be_rebuilt() -> anyhow::Result<()> {
        let id = "minecraft:chest";
        let xyz = [8, 160, 11];
        let mut data = b"\x0a\x08\x00\x02id\x00\x0fminecraft:chest\x03\x00\x01x\x00\x00\x00\x08\x03\x00\x01y\x00\x00\x00\xa0\x03\x00\x01z\x00\x00\x00\x0b\x09\x00\x05Items\x00\x00\x00\x00\x00\x00".to_vec();
        assert!(contents(id, xyz, data.clone()).is_some_and(|slots| slots.is_empty()));
        assert!(contents(id, [8, 161, 11], data.clone()).is_none());
        assert!(contents("minecraft:barrel", xyz, data.clone()).is_none());
        let mut root = unnamed(&mut data).ok_or_else(|| anyhow::anyhow!("invalid chest"))?;
        let encode = |root: &Compound| -> anyhow::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            to_binary(root, &mut bytes, "")?;
            bytes.drain(1..3);
            Ok(bytes)
        };
        let mut named = root.clone();
        named.insert("CustomName", "Private");
        assert!(contents(id, xyz, encode(&named)?).is_none());
        let mut diamond = Compound::new();
        diamond.insert("Slot", 5_i8);
        diamond.insert("id", "minecraft:diamond");
        diamond.insert("count", 7_i32);
        root.insert("Items", List::Compound(vec![diamond]));
        let occupied =
            contents(id, xyz, encode(&root)?).ok_or_else(|| anyhow::anyhow!("missing contents"))?;
        assert_eq!(
            &*occupied,
            &[Content {
                slot: 5,
                name: "minecraft:diamond".into(),
                count: 7
            }]
        );
        Ok(())
    }
}
