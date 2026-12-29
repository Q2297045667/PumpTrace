use super::Language;
use crate::transfer::Transfer;
use crate::{
    filter::{Action, Filter},
    items::Stack,
    now,
    storage::{Change, Delta, Loot, State, Store},
    world_label,
};
use anyhow::Result;
use pumpkin_plugin_api::TextComponent;

pub(crate) fn short(language: &Language<'_>, state: &State) -> String {
    let mut text = language.block_label(&state.name);
    if !state.props.is_empty() {
        let props = state
            .props
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>();
        text.push_str(&format!("[{}]", props.join(",")));
    }
    if let Some(contents) = &state.container {
        let mut slots = contents
            .iter()
            .take(3)
            .map(|s| format!("#{} {} ×{}", s.slot, language.material(&s.name), s.count))
            .collect::<Vec<_>>();
        if contents.len() > slots.len() {
            slots.push(format!("+{}", contents.len() - slots.len()));
        }
        text.push_str(&format!(" {{{}}}", slots.join(", ")));
    }
    text
}

pub(crate) fn coords([x, y, z]: [i32; 3]) -> String {
    format!("{x},{y},{z}")
}

pub(crate) fn age(timestamp: i64) -> String {
    let s = now().saturating_sub(timestamp).max(0);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

impl Language<'_> {
    pub(crate) fn slot_text(&self, d: &Delta) -> String {
        let label = match &d.store {
            Store::Ground(id) => format!(
                "{}#{}{}",
                self.text("ground", &[]),
                id.chars().take(8).collect::<String>(),
                d.ground_xyz
                    .map(|xyz| format!("@{}", coords(xyz)))
                    .unwrap_or_default()
            ),
            Store::Player(_) => self.text("inventory", &[]),
            Store::Ender(_) => self.text("ender", &[]),
            Store::Container(loc, name) => {
                format!("{}@{}", self.block_label(name), coords(loc.xyz))
            }
        };
        let item = |v: &Option<Stack>| {
            v.as_ref().map_or_else(
                || "∅".into(),
                |s| format!("{} ×{}", self.material(&s.name), s.count),
            )
        };
        format!(
            "{label}[{}] {} → {}",
            d.slot,
            item(&d.before),
            item(&d.after)
        )
    }

    pub(crate) fn history(&self, filter: &Filter) -> Result<Vec<TextComponent>> {
        self.history_page(filter, self.settings.config.page_size)
    }

    pub(crate) fn history_page(&self, filter: &Filter, limit: usize) -> Result<Vec<TextComponent>> {
        let rows = self
            .trace
            .lock()
            .db
            .select(filter, now(), limit, false, None)?;
        if rows.is_empty() {
            return Ok(vec![self.component("empty", &[])]);
        }
        let mut lines = vec![self.component(
            "history",
            &[
                ("page", filter.page.to_string()),
                (
                    "more",
                    if rows.len() > limit {
                        format!(" · p:{}", filter.page + 1)
                    } else {
                        String::new()
                    },
                ),
            ],
        )];
        for e in rows.into_iter().take(limit) {
            let rolled = e.rolled_by.map_or_else(String::new, |batch| {
                self.text("rolled", &[("id", &batch.to_string())])
            });
            let detail = match &e.change {
                Change::Audit(detail) if e.action == Action::Interact => self.block_label(detail),
                Change::Audit(detail) if e.action == Action::Piston => {
                    let (block, rest) = detail.split_once(' ').unwrap_or((detail, ""));
                    format!("{} {rest}", self.block_label(block))
                }
                Change::Audit(detail) => match (e.action, detail.as_str()) {
                    (Action::Session, "login") => self.text("session.login", &[]),
                    (Action::Session, "logout") => self.text("session.logout", &[]),
                    (Action::Manage, "cancelled item transfer") => {
                        self.text("manage.cancelled", &[])
                    }
                    _ => detail.clone(),
                },
                Change::Block {
                    detail: Some(text), ..
                } => text.replacen('\n', " ", 1).replace('\n', " | "),
                Change::Block {
                    before,
                    after,
                    loot,
                    ..
                } => {
                    let mut detail = format!("{} → {}", short(self, before), short(self, after));
                    match loot {
                        Loot::None => {}
                        Loot::Unresolved => detail.push_str(&self.text("items.unlinked", &[])),
                        Loot::Linked(slots) => {
                            for d in slots.iter().take(3) {
                                detail.push_str(" · ");
                                detail.push_str(&self.slot_text(d));
                            }
                            if slots.len() > 3 {
                                detail.push_str(&format!(" · +{}", slots.len() - 3));
                            }
                        }
                    }
                    detail
                }
                Change::Items(deltas) => {
                    let mut entries = deltas.iter().collect::<Vec<_>>();
                    entries.sort_by_key(|d| !matches!(d.store, Store::Ground(_)));
                    if let Some(item) = &filter.item {
                        entries.sort_by_key(|d| {
                            !d.before
                                .iter()
                                .chain(&d.after)
                                .any(|s| item.split(',').any(|name| s.name == name))
                        });
                    }
                    let mut text = entries
                        .iter()
                        .take(3)
                        .map(|d| self.slot_text(d))
                        .collect::<Vec<_>>()
                        .join(" · ");
                    if entries.len() > 3 {
                        text.push_str(&format!(" · +{}", entries.len() - 3));
                    }
                    if e.action.ground() && !Transfer::linked(e.action, deltas) {
                        text.push_str(&self.text("items.unlinked", &[]));
                    } else if crate::items::missing_destination(deltas) {
                        text.push_str(&self.text("items.missing_destination", &[]));
                    }
                    text
                }
            };
            lines.push(self.component(
                "history.row",
                &[
                    ("id", e.id.to_string()),
                    ("age", age(e.time)),
                    ("player", e.player),
                    ("action", self.text(e.action.as_str(), &[])),
                    ("detail", detail),
                    ("world", world_label(&e.loc.world).to_owned()),
                    ("pos", coords(e.loc.xyz)),
                    ("rolled", rolled),
                ],
            ));
        }
        Ok(lines)
    }
}
