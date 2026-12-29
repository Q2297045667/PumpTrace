//! An immutable PumpTrace message catalog, adapted from Pumpkin_Agent's plugin-i18n template.
mod files;
mod load;
mod template;

use files::{ENGLISH, normalize};
use std::{borrow::Cow, collections::HashMap, path::Path};
pub use template::{Color, Part, Template};

type Pack = HashMap<String, Template>;

pub struct Catalog {
    packs: HashMap<String, Pack>,
    default: String,
    client_language: bool,
    families: HashMap<String, String>,
}

impl Catalog {
    /// Validate every pack before seeding missing files or publishing a new snapshot.
    pub fn load(data_dir: &Path, seed: bool) -> Result<Self, String> {
        load::read(&data_dir.join("lang"), seed)
    }

    pub fn pack_count(&self) -> usize {
        self.packs.len()
    }

    fn client<'a>(&self, locale: Option<&'a str>) -> Option<&'a str> {
        locale.filter(|code| self.client_language && !code.is_empty())
    }

    /// Include locales without a plugin pack, since a Mojang dictionary may still exist.
    pub fn locales<'a>(
        &'a self,
        client: Option<&'a str>,
    ) -> impl Iterator<Item = Cow<'a, str>> + 'a {
        let client = self.client(client);
        let region = client.map(normalize);
        let generic = client
            .and_then(|code| code.split_once(['-', '_']))
            .map(|(name, _)| normalize(name));
        let family = generic
            .as_deref()
            .or(region.as_deref())
            .and_then(|code| self.families.get(code));
        let mut choices = [
            region,
            generic,
            family.map(|code| Cow::Borrowed(code.as_str())),
            Some(Cow::Borrowed(self.default.as_str())),
            Some(Cow::Borrowed(ENGLISH)),
        ];
        for i in 1..choices.len() {
            if choices[..i].contains(&choices[i]) {
                choices[i] = None;
            }
        }
        choices.into_iter().flatten()
    }

    pub fn message(&self, client: Option<&str>, key: &str) -> Option<&Template> {
        // The common exact match needs neither normalization nor family lookups.
        let first = self.client(client).unwrap_or(&self.default);
        if let Some(message) = self.packs.get(first).and_then(|pack| pack.get(key)) {
            return Some(message);
        }
        let lower = key
            .bytes()
            .any(|c| c.is_ascii_uppercase())
            .then(|| key.to_ascii_lowercase());
        let key = lower.as_deref().unwrap_or(key);
        self.locales(client)
            .find_map(|locale| self.packs.get(locale.as_ref())?.get(key))
    }

    /// Return the key if missing. Use Template::parts for client components.
    pub fn text<'a>(
        &'a self,
        client: Option<&str>,
        key: &'a str,
        args: &[(&str, &str)],
    ) -> Cow<'a, str> {
        self.message(client, key)
            .map_or(Cow::Borrowed(key), |t| t.render(args))
    }
}
