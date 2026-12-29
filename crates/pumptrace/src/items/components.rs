use anyhow::{Context, Result, ensure};
use pumpkin_plugin_api::common::{NbtEntry, NbtTag};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// Keep numeric types and float bits. Compound key order and WIT node indices are not item data.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(u32),
    Double(u64),
    String(String),
    Bytes(Vec<i8>),
    Ints(Vec<i32>),
    Longs(Vec<i64>),
    List(Vec<Tag>),
    Compound(BTreeMap<String, Tag>),
}

const MAX_NODES: usize = 65_536;

// Each nested tag occupies two levels of the journal's JSON recursion budget.
const MAX_DEPTH: usize = 48;

const MAX_ITEM_BYTES: usize = 1024 * 1024;

pub(super) fn check_tags(tags: &[NbtTag]) -> Result<()> {
    ensure!(tags.len() <= MAX_NODES, "too many item tags");
    let mut size = 0;
    for tag in tags {
        size += 1 + match tag {
            NbtTag::StringTag(s) => s.len(),
            NbtTag::ByteArray(v) => v.len(),
            NbtTag::IntArray(v) => size_of_val(v.as_slice()),
            NbtTag::LongArray(v) => size_of_val(v.as_slice()),
            NbtTag::ListTag(indices) => {
                let kind = |i: u32| tags.get(i as usize).map(std::mem::discriminant);
                ensure!(
                    indices
                        .windows(2)
                        .all(|pair| kind(pair[0]) == kind(pair[1])),
                    "mixed item list types"
                );
                4
            }
            NbtTag::Compound(entries) => entries.iter().map(|e| e.key.len()).sum(),
            _ => 8,
        };
        ensure!(size <= MAX_ITEM_BYTES, "item data too large");
    }
    Ok(())
}

impl Tag {
    pub(super) fn take(tags: &mut [Option<NbtTag>], index: u32, depth: usize) -> Result<Self> {
        ensure!(depth <= MAX_DEPTH, "item tags nested too deeply");
        let tag = tags
            .get_mut(index as usize)
            .and_then(Option::take)
            .context("invalid or repeated item tag reference")?;
        Ok(match tag {
            NbtTag::Byte(v) => Self::Byte(v),
            NbtTag::Short(v) => Self::Short(v),
            NbtTag::Int(v) => Self::Int(v),
            NbtTag::Long(v) => Self::Long(v),
            NbtTag::Float(v) => Self::Float(v.to_bits()),
            NbtTag::Double(v) => Self::Double(v.to_bits()),
            NbtTag::StringTag(v) => Self::String(v),
            NbtTag::ByteArray(v) => Self::Bytes(v),
            NbtTag::IntArray(v) => Self::Ints(v),
            NbtTag::LongArray(v) => Self::Longs(v),
            NbtTag::ListTag(indices) => Self::List(
                indices
                    .into_iter()
                    .map(|i| Self::take(tags, i, depth + 1))
                    .collect::<Result<_>>()?,
            ),
            NbtTag::Compound(entries) => {
                let mut fields = BTreeMap::new();
                for entry in entries {
                    let value = Self::take(tags, entry.value, depth + 1)?;
                    ensure!(
                        fields.insert(entry.key, value).is_none(),
                        "duplicate item tag key"
                    );
                }
                Self::Compound(fields)
            }
        })
    }

    pub(super) fn push(self, tags: &mut Vec<NbtTag>, depth: usize) -> Result<u32> {
        ensure!(depth <= MAX_DEPTH, "item tags nested too deeply");
        let tag = match self {
            Self::Byte(v) => NbtTag::Byte(v),
            Self::Short(v) => NbtTag::Short(v),
            Self::Int(v) => NbtTag::Int(v),
            Self::Long(v) => NbtTag::Long(v),
            Self::Float(v) => NbtTag::Float(f32::from_bits(v)),
            Self::Double(v) => NbtTag::Double(f64::from_bits(v)),
            Self::String(v) => NbtTag::StringTag(v),
            Self::Bytes(v) => NbtTag::ByteArray(v),
            Self::Ints(v) => NbtTag::IntArray(v),
            Self::Longs(v) => NbtTag::LongArray(v),
            Self::List(v) => NbtTag::ListTag(
                v.into_iter()
                    .map(|child| child.push(tags, depth + 1))
                    .collect::<Result<_>>()?,
            ),
            Self::Compound(fields) => NbtTag::Compound(
                fields
                    .into_iter()
                    .map(|(key, child)| {
                        Ok(NbtEntry {
                            key,
                            value: child.push(tags, depth + 1)?,
                        })
                    })
                    .collect::<Result<_>>()?,
            ),
        };
        ensure!(tags.len() < MAX_NODES, "too many item tags");
        let index = tags.len() as u32;
        tags.push(tag);
        Ok(index)
    }
}
