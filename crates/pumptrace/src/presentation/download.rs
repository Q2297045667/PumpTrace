//! Mojang hosts each language at its content hash. Pinning the asset index at build
//! time avoids a manifest, version, and asset index request at each startup.
mod asset;

use super::materials::LANGUAGES;
use crate::{Trace, warn};
use asset::{Asset, cache};
use pumpkin_plugin_api::Server;
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
struct Index {
    version: String,
    languages: HashMap<String, Asset>,
}

impl Trace {
    pub(crate) async fn load_materials(&self, server: &Server) {
        let Ok(index) =
            serde_json::from_str::<Index>(include_str!("../../../../assets/materials/mojang.json"))
        else {
            return warn("invalid bundled language index");
        };
        if index.version != server.get_minecraft_version() {
            return warn("no matching Mojang asset index, using bundled material names");
        }

        let directory = self.0.dir.join("mojang").join(index.version);
        let mut pending = Vec::new();
        for (i, locale) in LANGUAGES.iter().enumerate() {
            let Some(asset) = index.languages.get(*locale) else {
                continue;
            };
            let path = directory.join(format!("{locale}.json"));
            if let Ok(dict) = asset.cached(&path) {
                let _ = self.0.materials.dictionaries[i].set(dict);
            } else {
                pending.push((i, path));
            }
        }
        if pending.is_empty() || !self.settings().config.download_translations {
            return;
        }

        // A scheduled HTTP callback can delay the first login and tick callbacks.
        // Finish the bounded warm-up before registering game events.
        let downloads = pending.into_iter().map(|(i, path)| {
            let locale = LANGUAGES[i];
            let asset = &index.languages[locale];
            let directory = &directory;
            async move {
                match asset
                    .fetch()
                    .await
                    .and_then(|bytes| Ok((asset.decode(&bytes)?, bytes)))
                {
                    Ok((dict, bytes)) => {
                        let _ = self.0.materials.dictionaries[i].set(dict);
                        if let Err(e) = cache(directory, &path, &bytes) {
                            warn(format!("could not cache {locale}: {e}"));
                        }
                    }
                    Err(e) => warn(format!(
                        "Mojang {locale}: {e}, using bundled material names"
                    )),
                }
            }
        });
        let downloads = futures_util::future::join_all(downloads);
        #[cfg(target_os = "wasi")]
        {
            use futures_util::future::{Either, select};
            const DOWNLOAD_BUDGET_NS: u64 = 5_000_000_000;
            let timeout = wasip3::clocks::monotonic_clock::wait_for(DOWNLOAD_BUDGET_NS);
            if let Either::Right(_) = select(downloads, std::pin::pin!(timeout)).await {
                warn("language download timed out, using bundled material names");
            }
        }
        #[cfg(not(target_os = "wasi"))]
        downloads.await;
    }
}
