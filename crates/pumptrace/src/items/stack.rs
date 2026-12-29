use super::{Stack, Tag, components::check_tags};
use anyhow::{Context, Result, bail, ensure};
use pumpkin_plugin_api::{ItemStack, common::NbtTree};
use std::collections::BTreeMap;

impl Stack {
    pub(crate) fn same_item(&self, other: &Self) -> bool {
        self.name == other.name && self.components == other.components
    }

    pub(crate) fn enchant_level(&self, id: Option<&str>) -> u32 {
        ["minecraft:enchantments", "minecraft:stored_enchantments"]
            .into_iter()
            .filter_map(|key| match self.components.get(key) {
                Some(Tag::Compound(values)) => Some(values),
                _ => None,
            })
            .flat_map(|values| values.iter())
            .filter_map(|(name, value)| match value {
                Tag::Int(level)
                    if id.is_none_or(|id| {
                        id == name || id.strip_prefix("minecraft:") == Some(name.as_str())
                    }) =>
                {
                    u32::try_from(*level).ok()
                }
                _ => None,
            })
            .max()
            .unwrap_or_default()
    }

    fn from_tree(tree: NbtTree) -> Result<Self> {
        check_tags(&tree.tags)?;
        let mut tags: Vec<_> = tree.tags.into_iter().map(Some).collect();
        let Tag::Compound(mut fields) = Tag::take(&mut tags, tree.root, 0)? else {
            bail!("expected item compound")
        };
        ensure!(tags.iter().all(Option::is_none), "unused item tags");
        let (Some(Tag::String(name)), Some(Tag::Int(count)), Some(Tag::Compound(components))) = (
            fields.remove("id"),
            fields.remove("count"),
            fields.remove("components"),
        ) else {
            bail!("incomplete item data")
        };
        ensure!(
            fields.is_empty() && !name.is_empty() && count > 0,
            "invalid item data"
        );
        Ok(Self {
            name,
            count: u8::try_from(count)?,
            components,
        })
    }

    fn to_tree(&self) -> Result<NbtTree> {
        let mut tags = Vec::new();
        let root = Tag::Compound(BTreeMap::from([
            ("id".into(), Tag::String(self.name.clone())),
            ("count".into(), Tag::Int(i32::from(self.count))),
            ("components".into(), Tag::Compound(self.components.clone())),
        ]))
        .push(&mut tags, 0)?;
        check_tags(&tags)?;
        Ok(NbtTree { root, tags })
    }

    pub(crate) async fn read(stack: &ItemStack) -> Result<Self> {
        let tree = stack
            .to_nbt()
            .await
            .map_err(anyhow::Error::msg)?
            .context("non-empty inventory slot lost its stack")?;
        Self::from_tree(tree)
    }

    pub(super) fn decode(&self) -> Result<ItemStack> {
        ItemStack::from_nbt(&self.to_tree()?).context("unsupported item data")
    }

    pub(crate) async fn checked(&self) -> Result<ItemStack> {
        let stack = self.decode()?;
        ensure!(
            self.count <= stack.get_max_count().await,
            "invalid stack size"
        );
        ensure!(
            &Self::read(&stack).await? == self,
            "item changed during NBT round trip"
        );
        Ok(stack)
    }

    // The held slot is a durable receipt, never a copy of the actual item.
    // The key is specific to one participant, transfer and slot.
    pub(crate) fn receipt(token: &str, owner: &str, slot: usize, ender: bool) -> Self {
        Self {
            name: "minecraft:paper".into(),
            count: 1,
            components: BTreeMap::from([(
                "minecraft:custom_data".into(),
                Tag::Compound(BTreeMap::from([(
                    "PumpTraceHold".into(),
                    Tag::String(format!("{token}/{owner}/{ender}/{slot}")),
                )])),
            )]),
        }
    }

    pub(crate) fn is_receipt(&self) -> bool {
        matches!(self.components.get("minecraft:custom_data"), Some(Tag::Compound(data)) if data.contains_key("PumpTraceHold"))
    }
}

#[cfg(test)]
mod tests;
