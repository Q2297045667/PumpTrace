use super::{Session, query::scope};
use crate::{
    filter::{Action, Filter},
    now,
    rollback::Targets,
    storage::purge::Purge,
    world_label,
};
use anyhow::Result;

impl Session<'_> {
    pub(super) fn purge(&self, input: &str) -> Result<i32> {
        let mut terms = vec![];
        let mut region = false;
        let mut global = false;
        for term in input.split_whitespace() {
            match term.split_once(':') {
                Some(("w" | "r", _)) if !region => {
                    region = true;
                    if let Some(world) = term.strip_prefix("r:#") {
                        global = world == "global";
                        if !global {
                            terms.push(format!("w:{world}"));
                        }
                    } else {
                        terms.push(term.to_owned());
                    }
                }
                Some(("t" | "a" | "i" | "e", _)) => terms.push(term.to_owned()),
                _ => return Ok(self.fail("purge.usage")),
            }
        }
        let mut filter = match Filter::parse(&terms.join(" "), false) {
            Ok(filter) => filter,
            Err(key) => return Ok(self.fail(key)),
        };
        let Some(seconds) = filter.seconds.take().filter(|_| filter.min_age.is_none()) else {
            return Ok(self.fail("purge.usage"));
        };
        if !matches!(
            filter.action,
            None | Some(Action::Kill | Action::Place | Action::Break)
        ) || !filter.exclude_users.is_empty()
            || (filter.radius.is_some()
                && !filter.blocks_only
                && filter.action.is_none()
                && filter.item.is_none())
        {
            return Ok(self.fail("purge.usage"));
        }
        if !global && let Err(key) = scope(&mut filter, self.player.as_ref(), self.server) {
            return Ok(self.fail(key));
        }
        filter.sensitive = true;
        let cutoff = now().saturating_sub(seconds);
        let limit = self.trace.settings().config.max_edits;
        let purge = Purge::preview(&self.trace.lock().db, cutoff, filter, limit)?;
        if purge.ids.is_empty() {
            return Ok(self.fail("empty"));
        }
        self.send(
            "purge.preview",
            &[
                ("count", purge.ids.len().to_string()),
                ("cutoff", cutoff.to_string()),
                (
                    "world",
                    purge
                        .filter
                        .world
                        .as_deref()
                        .map_or("*", world_label)
                        .into(),
                ),
            ],
        );
        Ok(self.offer(Targets::Purge(purge), None))
    }
}
