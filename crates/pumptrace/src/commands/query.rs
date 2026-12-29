use super::{Session, permission};
use crate::{
    filter::{Action, Filter},
    tracking::coordinates,
    world_key, world_label,
};
use pumpkin_plugin_api::{Player, Server};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Query {
    Lookup,
    Near,
    Rollback,
    Restore,
}

#[derive(Clone)]
pub(crate) struct Lookup {
    pub(super) filter: Filter,
    pub(super) limit: usize,
    pub(super) summary: bool,
    pub(super) count: bool,
}

pub(super) fn scope(
    filter: &mut Filter,
    player: Option<&Player>,
    server: &Server,
) -> Result<(), &'static str> {
    let here = player.map(|p| world_key(&p.get_world()));
    filter.world = match &filter.world {
        Some(name) => {
            let mut matches = server.get_all_worlds().into_iter().filter(|w| {
                w.get_name() == *name
                    || w.get_dimension() == *name
                    || world_label(&world_key(w)) == name
            });
            let world = matches.next().ok_or("world")?;
            if matches.next().is_some() {
                return Err("world");
            }
            Some(world_key(&world))
        }
        None => here.clone(),
    };
    if filter.radius.is_some() && filter.at.is_none() {
        let player = player.filter(|_| filter.world == here).ok_or("center")?;
        filter.at = Some(coordinates(player.get_position()));
    }
    if filter.at.is_some() && filter.world.is_none() {
        return Err("center");
    }
    Ok(())
}

impl Session<'_> {
    pub(super) fn criteria(&self, kind: Query, input: &str) -> Result<Lookup, &'static str> {
        let write = matches!(kind, Query::Rollback | Query::Restore);
        let mut count = false;
        let mut summary = false;
        let mut all = false;
        let mut global = false;
        let mut has_radius = false;
        let mut terms = Vec::new();
        for term in input.split_whitespace() {
            match term {
                "#count" if !write => count = true,
                "#summary" if !write => summary = true,
                "#preview" | "#verbose" | "#silent" if write => {}
                word if word.starts_with("r:#") => {
                    if has_radius || word.len() <= 3 {
                        return Err("filter.radius");
                    }
                    all = true;
                    has_radius = true;
                    global = word == "r:#global";
                    if !global {
                        terms.push(format!("w:{}", &word[3..]));
                    }
                }
                other => {
                    if other.starts_with("r:") {
                        if has_radius {
                            return Err("filter.radius");
                        }
                        has_radius = true;
                    }
                    terms.push(other.to_owned());
                }
            }
        }
        if kind == Query::Near && !has_radius {
            terms.push("r:5".into());
        }
        if all && write {
            terms.push("r:0".into());
        }

        let mut filter = Filter::parse(&terms.join(" "), write)?;
        if all {
            if filter.at.is_some() || (global && filter.world.is_some()) {
                return Err("filter.radius");
            }
            filter.radius = None;
        }
        if !global {
            scope(&mut filter, self.player.as_ref(), self.server)?;
        }
        Ok(Lookup {
            filter,
            limit: self.trace.settings().config.page_size,
            summary,
            count,
        })
    }

    pub(super) async fn authorize_filter(&self, filter: &mut Filter) -> bool {
        filter.sensitive = self.sender.has_permission(permission("sensitive")).await;
        filter.sensitive
            || !matches!(
                filter.action,
                Some(Action::Chat | Action::Command | Action::Sign)
            )
    }
}
