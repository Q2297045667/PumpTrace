use super::Language;
use pumptrace_i18n::Catalog;
use std::{
    collections::HashMap,
    sync::{LazyLock, OnceLock},
};

pub(super) const LANGUAGES: [&str; 3] = ["zh_cn", "zh_tw", "zh_hk"];
pub(super) type Dictionary = HashMap<String, String>;

#[derive(Default)]
pub(crate) struct Materials {
    pub(super) dictionaries: [OnceLock<Dictionary>; LANGUAGES.len()],
}

struct Name {
    key: &'static str,
    en: &'static str,
    zh: &'static str,
}

#[derive(Default)]
struct Registry {
    items: HashMap<&'static str, Name>,
    blocks: HashMap<&'static str, Name>,
}

// The two registries often share a key. Others differ (wheat) or use an alias
// (wall_torch). tools/update-materials.py gets the actual keys from Pumpkin's assets.
static NAMES: LazyLock<Registry> = LazyLock::new(|| {
    let mut registry = Registry::default();
    for row in include_str!("../../../../assets/materials/vanilla.tsv").lines() {
        let mut fields = row.split('\t');
        if let (Some(id), Some(key), Some(en), Some(zh)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        {
            let names = if key.starts_with("block.") {
                &mut registry.blocks
            } else {
                &mut registry.items
            };
            names.insert(id, Name { key, en, zh });
        }
    }
    registry
});

impl Materials {
    fn label(&self, language: Option<usize>, id: &str, block: bool) -> String {
        let short = id.strip_prefix("minecraft:").unwrap_or(id);
        let name = if block {
            NAMES.blocks.get(short)
        } else {
            NAMES.items.get(short).or_else(|| NAMES.blocks.get(short))
        };
        let Some(name) = name else {
            return id.to_owned();
        };
        let localized = match language {
            None => name.en,
            Some(index) => self.dictionaries[index]
                .get()
                .and_then(|dict| dict.get(name.key))
                .map_or(name.zh, String::as_str),
        };
        format!("{localized} ({id})")
    }
}

pub(super) fn dictionary(catalog: &Catalog, client: Option<&str>) -> Option<usize> {
    for locale in catalog.locales(client) {
        if locale == "en_us" {
            break;
        }
        if let Some(index) = LANGUAGES.iter().position(|&name| name == locale) {
            return Some(index);
        }
    }
    None
}

impl Language<'_> {
    pub(crate) fn material(&self, id: &str) -> String {
        self.trace.0.materials.label(self.dictionary, id, false)
    }

    pub(crate) fn block_label(&self, id: &str) -> String {
        self.trace.0.materials.label(self.dictionary, id, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_registry_keys_without_translating_foreign_ids() {
        let materials = Materials::default();
        assert_eq!(
            materials.label(Some(0), "minecraft:wheat", false),
            "小麦 (minecraft:wheat)"
        );
        assert_eq!(
            materials.label(Some(0), "minecraft:wheat", true),
            "小麦植株 (minecraft:wheat)"
        );
        assert_eq!(
            materials.label(None, "wall_torch", true),
            "Torch (wall_torch)"
        );
        assert_eq!(materials.label(Some(0), "mod:wheat", false), "mod:wheat");
        materials.dictionaries[1]
            .get_or_init(|| Dictionary::from([("item.minecraft.diamond".into(), "鑽石".into())]));
        assert_eq!(materials.label(Some(1), "diamond", false), "鑽石 (diamond)");
        assert_eq!(materials.label(Some(1), "wheat", false), "小麦 (wheat)");
    }
}
