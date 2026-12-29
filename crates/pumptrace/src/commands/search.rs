//! Schedule bounded scans. No player or world handle outlives its callback.
mod results;
mod scan;

use results::Results;

use super::Session;
use crate::{
    Trace,
    filter::{Action, material},
    storage::Location,
    tracking::location,
    warn,
};
use pumpkin_plugin_api::{
    scheduler,
    uuid::{self, Uuid},
};

const MAX_SEARCHES: usize = 4;
const MAX_RADIUS: usize = 8;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Inventory,
    EnderChest,
    Enchantment,
    Container,
}

enum Scope {
    Players(Vec<Uuid>),
    Containers(usize),
}

struct Search {
    viewer: String,
    entity: u32,
    origin: Location,
    command: &'static str,
    kind: Kind,
    scope: Scope,
    item: String,
    minimum: u32,
    index: usize,
    results: Results,
}

fn parse(kind: Kind, args: &[&str]) -> Option<(String, u32, usize)> {
    let (args, page) = match args.split_last() {
        Some((arg, rest)) if arg.starts_with("p:") => (rest, arg[2..].parse::<usize>().ok()?),
        _ => (args, 1),
    };
    if !(1..=1000).contains(&page) {
        return None;
    }
    let enchant = kind == Kind::Enchantment;
    let (name, value) = match args {
        [] if enchant => ("*", 1),
        [n] if enchant && n.bytes().all(|b| b.is_ascii_digit()) => ("*", n.parse().ok()?),
        [id] => (*id, if kind == Kind::Container { 4 } else { 1 }),
        [id, n] => (*id, n.parse::<u32>().ok()?),
        _ => return None,
    };
    if value == 0 || (kind == Kind::Container && value as usize > MAX_RADIUS) {
        return None;
    }
    let item = if enchant && name == "*" {
        "*".to_owned()
    } else {
        material(&name.to_ascii_lowercase())?
    };
    Some((item, value, page))
}

impl Session<'_> {
    pub(super) fn search(&self, kind: Kind, input: &str) -> i32 {
        let Some(actor) = &self.player else {
            return self.fail("player");
        };
        let args: Vec<_> = input.split_ascii_whitespace().collect();
        let Some((item, minimum, page)) = parse(kind, &args) else {
            return self.fail("inventory.search");
        };
        let origin = location(actor);
        let limit = self.trace.settings().config.page_size;
        let scope = if kind == Kind::Container {
            Scope::Containers(minimum as usize)
        } else {
            let mut players: Vec<_> = self
                .server
                .get_all_players()
                .into_iter()
                .map(|p| p.get_id())
                .collect();
            players.sort_by_key(|id| (id.high, id.low));
            Scope::Players(players)
        };
        let scan = Search {
            viewer: self.owner.clone(),
            entity: actor.as_entity().get_id(),
            origin: origin.clone(),
            command: self.action,
            kind,
            scope,
            item: item.clone(),
            minimum,
            index: 0,
            results: Results::new(page, limit),
        };
        let mut rt = self.trace.lock();
        if rt.scans.len() >= MAX_SEARCHES || rt.scans.contains_key(&self.owner) {
            drop(rt);
            return self.fail("busy");
        }
        let task = scan.schedule(self.trace.clone());
        rt.scans.insert(self.owner.clone(), task);
        drop(rt);
        self.trace.audit_record(
            Some(actor),
            origin,
            Action::Manage,
            format!("{} {item} {minimum}", self.action),
        );
        self.send("inventory.searching", &[]);
        1
    }
}

impl Search {
    fn schedule(mut self, trace: Trace) -> u32 {
        scheduler::schedule_delayed_task(1, move |server| async move {
            let viewer = uuid::parse(&self.viewer)
                .and_then(|id| server.get_player_by_uuid(id))
                .filter(|p| p.as_entity().get_id() == self.entity);
            if let Some(viewer) = viewer {
                match self.run(&trace, &server, &viewer).await {
                    Ok(true) => {
                        let mut rt = trace.lock();
                        if let Some(task) = rt.scans.get_mut(&self.viewer) {
                            *task = self.schedule(trace.clone());
                        }
                        return;
                    }
                    Ok(false) => {}
                    Err(err) => {
                        warn(err);
                        trace.tell(&viewer, "error", &[]);
                    }
                }
            }
            trace.lock().scans.remove(&self.viewer);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_rejects_unbounded_areas_and_distinguishes_levels_from_items() {
        assert!(parse(Kind::Container, &["diamond", "9"]).is_none());
        assert!(parse(Kind::Inventory, &["diamond", "p:0"]).is_none());
        assert!(parse(Kind::Inventory, &["diamond", "0"]).is_none());
        assert_eq!(
            parse(Kind::Enchantment, &["5", "p:3"]),
            Some(("*".into(), 5, 3))
        );
        assert_eq!(
            parse(Kind::Inventory, &["Diamond", "2"]),
            Some(("minecraft:diamond".into(), 2, 1))
        );
    }
}
