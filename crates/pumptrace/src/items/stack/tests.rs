use super::*;
use pumpkin_plugin_api::common::{NbtEntry, NbtTag};

fn entry(key: &str, value: u32) -> NbtEntry {
    NbtEntry {
        key: key.into(),
        value,
    }
}

#[test]
fn journal_preserves_typed_components_and_removals() -> Result<()> {
    let stack = Stack::from_tree(NbtTree {
        root: 0,
        tags: vec![
            NbtTag::Compound(vec![
                entry("id", 1),
                entry("count", 2),
                entry("components", 3),
            ]),
            NbtTag::StringTag("minecraft:stone".into()),
            NbtTag::Int(7),
            NbtTag::Compound(vec![
                entry("minecraft:custom_data", 4),
                entry("!minecraft:lore", 8),
            ]),
            NbtTag::Compound(vec![entry("values", 5), entry("ids", 7)]),
            NbtTag::ListTag(vec![6]),
            NbtTag::Float(-0.0),
            NbtTag::LongArray(vec![i64::MAX, -1]),
            NbtTag::Compound(vec![]),
        ],
    })?;
    let json = serde_json::to_string(&stack)?;
    let saved: Stack = serde_json::from_str(&json)?;
    assert_eq!(saved.count, 7);
    assert_eq!(saved.name, "minecraft:stone");
    assert_eq!(
        saved.components["!minecraft:lore"],
        Tag::Compound(BTreeMap::new())
    );
    let tree = saved.to_tree()?;
    assert!(
        tree.tags
            .iter()
            .any(|tag| matches!(tag, NbtTag::LongArray(ids) if ids == &[i64::MAX, -1]))
    );
    assert!(
        tree.tags
            .iter()
            .any(|tag| matches!(tag, NbtTag::Float(v) if v.to_bits() == 0x8000_0000))
    );
    assert_eq!(Stack::from_tree(tree)?, stack);
    Ok(())
}

#[test]
fn ambiguous_or_cyclic_tags_are_never_flattened_into_an_item() {
    assert!(check_tags(&[NbtTag::ListTag(vec![1, 2]), NbtTag::Byte(1), NbtTag::Int(2)]).is_err());
    for fields in [
        vec![entry("id", 1), entry("id", 2)],
        vec![entry("cycle", 0)],
        vec![entry("invalid", 3)],
    ] {
        let mut tags = [
            Some(NbtTag::Compound(fields)),
            Some(NbtTag::Byte(1)),
            Some(NbtTag::Byte(2)),
        ];
        assert!(Tag::take(&mut tags, 0, 0).is_err());
    }
}
