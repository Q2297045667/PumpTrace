//! Compare sign data and verify storage blocks before changing their block state.
mod container;

use crate::{events::pos, items, storage::State};
use container::storage_block;
use pumpkin_plugin_api::{BlockState, World};
use valence_nbt::{Compound, List, Value, from_binary, to_binary};

const MAX_NBT_BYTES: usize = 32 * 1024;

// Pumpkin writes unnamed NBT with unordered compound keys. Sort them before
// comparison, including the nested text components on both faces.
fn unnamed(data: &mut Vec<u8>) -> Option<Compound> {
    if data.is_empty() || data.len() > MAX_NBT_BYTES {
        return None;
    }
    data.splice(1..1, [0, 0]);
    let mut input = data.as_slice();
    let (root, _) = from_binary::<String>(&mut input).ok()?;
    input.is_empty().then_some(root)
}

fn sign_type(block: &str) -> Option<&'static str> {
    if block.ends_with("_hanging_sign") {
        Some("minecraft:hanging_sign")
    } else if block.ends_with("_sign") {
        Some("minecraft:sign")
    } else {
        None
    }
}

fn decode_sign(block: &str, data: &mut Vec<u8>) -> Option<Compound> {
    let kind = sign_type(block)?;
    let root = unnamed(data)?;
    if !matches!(root.get("id"), Some(Value::String(name)) if name==kind)
        || !matches!(root.get("front_text"), Some(Value::Compound(_)))
        || !matches!(root.get("back_text"), Some(Value::Compound(_)))
    {
        return None;
    }
    Some(root)
}

fn read_sign(world: &World, xyz: [i32; 3], block: &str) -> Option<Vec<u8>> {
    canonical_sign(block, world.get_block_entity_nbt(pos(xyz))?)
}

fn canonical_sign(block: &str, mut data: Vec<u8>) -> Option<Vec<u8>> {
    let root = decode_sign(block, &mut data)?;
    data.clear();
    to_binary(&root, &mut data, "").ok()?;
    data.drain(1..3);
    Some(data)
}

impl State {
    pub fn live(world: &World, xyz: [i32; 3], block: &BlockState, signs: bool) -> Self {
        let mut state = Self::snapshot(block);
        if signs && sign_type(&state.name).is_some() {
            state.sign = read_sign(world, xyz, &state.name);
        } else if storage_block(&state.name, block) {
            state.container = container::read(world, xyz, &state.name);
        }
        state
    }

    pub fn valid_entity(&self, block: &BlockState) -> bool {
        match (&self.sign, &self.container) {
            (Some(data), None) => {
                block.block_entity_type != u16::MAX
                    && canonical_sign(&self.name, data.clone()).as_ref() == Some(data)
            }
            (None, Some(list)) => {
                block.block_entity_type != u16::MAX
                    && list.is_empty()
                    && storage_block(&self.name, block)
            }
            (None, None) => block.block_entity_type == u16::MAX,
            (Some(_), Some(_)) => false,
        }
    }

    pub fn matches_live(&self, world: &World, xyz: [i32; 3], id: u16) -> bool {
        world.get_block_state_id(pos(xyz)) == id
            && self.container.as_ref().is_none_or(|list| {
                list.is_empty()
                    && container::read(world, xyz, &self.name).is_some_and(|live| live.is_empty())
                    && !items::container_busy(world, xyz)
            })
            && self
                .sign
                .as_ref()
                .is_none_or(|data| read_sign(world, xyz, &self.name).as_ref() == Some(data))
    }

    pub fn sign_text(&self) -> Option<String> {
        let root = decode_sign(&self.name, &mut self.sign.clone()?)?;
        let face = |key: &str| -> Option<String> {
            let Value::Compound(side) = root.get(key)? else {
                return None;
            };
            let Value::List(List::Compound(lines)) = side.get("messages")? else {
                return None;
            };
            let text = lines
                .iter()
                .take(4)
                .map(|line| match line.get("text") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => "…",
                })
                .collect::<Vec<_>>()
                .join(" | ");
            Some(crate::events::audit::line(&text))
        };
        Some(format!("{} / {}", face("front_text")?, face("back_text")?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sign_compound_order_is_irrelevant_but_wrong_entity_types_are_rejected() -> anyhow::Result<()>
    {
        let mut bytes = b"\x0a\x08\x00\x02id\x00\x0eminecraft:sign\x0a\x00\x0afront_text\x00\x0a\x00\x09back_text\x00\x00".to_vec();
        let sorted = canonical_sign("minecraft:oak_wall_sign", bytes.clone())
            .ok_or_else(|| anyhow::anyhow!("valid sign"))?;
        assert_ne!(sorted, bytes);
        assert_eq!(
            canonical_sign("minecraft:oak_sign", sorted.clone()),
            Some(sorted)
        );
        assert!(canonical_sign("minecraft:oak_hanging_sign", bytes.clone()).is_none());
        assert!(canonical_sign("minecraft:chest", bytes.clone()).is_none());
        bytes.pop();
        assert!(canonical_sign("minecraft:oak_sign", bytes).is_none());
        Ok(())
    }
}
