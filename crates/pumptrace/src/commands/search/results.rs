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

#[cfg(test)]
mod tests {
    use super::Results;

    #[test]
    fn a_missing_page_is_not_reported_as_page_two_of_one() {
        let mut results = Results::new(2, 2);
        for _ in 0..2 {
            results.record(1, String::new);
        }
        assert_eq!(results.pages(), None);
        results.record(1, String::new);
        assert_eq!(results.pages(), Some(2));
        assert_eq!(Results::new(1, 2).pages(), Some(1));
    }

    #[test]
    fn count_includes_unrendered_matches_on_both_sides_of_the_page() {
        let mut results = Results::new(2, 2);
        let mut rendered = Vec::new();
        for name in ["A", "B", "C", "D", "E"] {
            results.record(1, || {
                rendered.push(name);
                name.to_owned()
            });
        }
        assert_eq!(results.found, 5);
        assert_eq!(rendered, ["C", "D"]);
        assert_eq!(results.rows, [("C".into(), 1), ("D".into(), 1)]);
    }
}
