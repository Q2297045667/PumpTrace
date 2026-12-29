use super::{Kind, Search};
use crate::Trace;
use pumpkin_plugin_api::Player;

pub(super) struct Results {
    page: usize,
    limit: usize,
    found: usize,
    rows: Vec<(String, u32)>,
}

impl Results {
    pub(super) fn new(page: usize, limit: usize) -> Self {
        Self {
            page,
            limit,
            found: 0,
            rows: Vec::new(),
        }
    }

    fn pages(&self) -> Option<usize> {
        let pages = self.found.div_ceil(self.limit).max(1);
        (self.page <= pages).then_some(pages)
    }

    // Keep counting off-page matches without looking up names or formatting rows.
    pub(super) fn record(&mut self, count: u32, render: impl FnOnce() -> String) {
        if self.found >= (self.page - 1) * self.limit && self.rows.len() < self.limit {
            self.rows.push((render(), count));
        }
        self.found += 1;
    }
}

impl Search {
    pub(super) fn send_results(&mut self, trace: &Trace, viewer: &Player) {
        let results = &mut self.results;
        let language = trace.language(Some(viewer));
        let Some(pages) = results.pages() else {
            language.tell(viewer, "empty", &[]);
            return;
        };
        let label = if self.kind == Kind::Enchantment {
            self.item.clone()
        } else {
            language.material(&self.item)
        };
        language.tell(
            viewer,
            "inventory.results",
            &[
                ("item", label),
                ("count", results.found.to_string()),
                ("page", results.page.to_string()),
                ("pages", pages.to_string()),
            ],
        );
        let key = if self.kind == Kind::Enchantment {
            "inventory.level"
        } else {
            "inventory.result"
        };
        for (name, count) in results.rows.drain(..) {
            language.tell(viewer, key, &[("name", name), ("count", count.to_string())]);
        }
    }
}
