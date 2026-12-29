use super::{Lookup, Session, query::Query};
use anyhow::Result;

impl Session<'_> {
    pub(super) fn inspect(&self) -> i32 {
        if self.player.is_none() {
            return self.fail("player");
        }
        let enabled = {
            let mut rt = self.trace.lock();
            if rt.inspectors.remove(&self.owner) {
                false
            } else {
                rt.inspectors.insert(self.owner.clone())
            }
        };
        self.send(if enabled { "inspect.on" } else { "inspect.off" }, &[]);
        1
    }

    pub(super) async fn lookup(&self, kind: Query, input: &str) -> Result<i32> {
        if kind == Query::Lookup
            && !input.is_empty()
            && input.bytes().all(|c| c.is_ascii_digit() || c == b':')
        {
            return self.page(input).await;
        }
        match self.criteria(kind, input) {
            Ok(query) => self.show(query).await,
            Err(key) => Ok(self.fail(key)),
        }
    }

    async fn show(&self, mut query: Lookup) -> Result<i32> {
        // Recheck sensitive access even when the player is paging an earlier search.
        if !self.authorize_filter(&mut query.filter).await {
            return Ok(self.fail("denied"));
        }
        let language = self.language();
        let filter = &query.filter;
        if query.count || query.summary {
            let (count, rows) = self
                .trace
                .lock()
                .db
                .report(filter, query.limit, query.summary)?;
            self.send("query.count", &[("count", count.to_string())]);
            for (who, action, name, count) in rows.iter().take(query.limit) {
                let label = match action.as_str() {
                    "place" | "break" | "explosion" | "natural" | "interact" | "piston"
                    | "sign" => language.block_label(name),
                    _ => language.material(name),
                };
                language.send(
                    self.sender,
                    if label.is_empty() {
                        "query.summary.action"
                    } else {
                        "query.summary"
                    },
                    &[
                        ("player", who.clone()),
                        ("action", language.text(action, &[])),
                        ("item", label),
                        ("count", count.to_string()),
                    ],
                );
            }
            if rows.len() > query.limit {
                self.send("page.next", &[("page", (filter.page + 1).to_string())]);
            }
        } else {
            for line in language.history_page(filter, query.limit)? {
                self.sender.send_message(line);
            }
        }
        self.trace.lock().searches.insert(self.owner.clone(), query);
        Ok(1)
    }

    pub(super) async fn page(&self, input: &str) -> Result<i32> {
        let Some(mut previous) = self.trace.lock().searches.get(&self.owner).cloned() else {
            return Ok(self.fail("page.none"));
        };
        let (page, size) = input
            .split_once(':')
            .map_or((input, None), |(p, s)| (p, Some(s)));
        let Some(n) = page.parse::<i64>().ok().filter(|n| (1..=1000).contains(n)) else {
            return Ok(self.fail("filter.page"));
        };
        if let Some(size) = size {
            let Some(limit) = size.parse::<usize>().ok().filter(|n| (1..=20).contains(n)) else {
                return Ok(self.fail("filter.page"));
            };
            previous.limit = limit;
        }
        previous.filter.page = n;
        self.show(previous).await
    }
}
