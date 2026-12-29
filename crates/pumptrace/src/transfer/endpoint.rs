use super::Updates;
use crate::{
    Runtime, Trace, ground,
    items::{self, Slots},
    storage::{Location, Store},
    tracking, unique_worlds,
};
use anyhow::{Context, Result, ensure};
use pumpkin_plugin_api::{Player, Server, World, uuid};
use std::collections::BTreeMap;

pub(super) enum Endpoint {
    Player(Player),
    Ender(Player),
    Container(World, Location, String),
    Ground(World, Location, String),
}

pub(super) fn same_session(server: &Server, player: &Player) -> bool {
    // Online players watching the credits are absent from the world save list.
    let entity = player.as_entity().get_id();
    player
        .get_world()
        .get_entity_by_uuid(player.get_id())
        .is_some_and(|p| p.get_id() == entity)
        && server
            .get_player_by_uuid(player.get_id())
            .is_some_and(|live| live.as_entity().get_id() == entity)
}

impl Endpoint {
    pub(super) fn resolve(
        server: &Server,
        store: &Store,
        locations: &BTreeMap<String, Location>,
    ) -> Option<Self> {
        match store {
            Store::Player(id) | Store::Ender(id) => {
                let p = server.get_player_by_uuid(uuid::parse(id)?)?;
                if items::busy(&p) {
                    return None;
                }
                Some(if matches!(store, Store::Player(_)) {
                    Self::Player(p)
                } else {
                    Self::Ender(p)
                })
            }
            Store::Ground(id) => {
                let loc = locations.get(id)?;
                let uuid = uuid::parse(id)?;
                let mut worlds = unique_worlds(server);
                let world = worlds.remove(&loc.world)?;
                if server.get_all_worlds().iter().any(|w| {
                    crate::world_key(w) != loc.world && w.get_entity_by_uuid(uuid).is_some()
                }) {
                    return None;
                }
                Some(Self::Ground(world, loc.clone(), id.clone()))
            }
            Store::Container(loc, name) => {
                let world = unique_worlds(server).remove(&loc.world)?;
                if items::container_busy(&world, loc.xyz) {
                    return None;
                }
                Some(Self::Container(world, loc.clone(), name.clone()))
            }
        }
    }

    pub(super) async fn read(&self) -> Result<Slots> {
        let contents = match self {
            Self::Ground(w, loc, id) => return ground::read(w, loc, id).await,
            Self::Player(p) => items::player(p),
            Self::Ender(p) => items::ender(p),
            Self::Container(w, loc, name) => {
                tracking::container(w, loc, name).context("container changed or unavailable")?
            }
        };
        contents.encode().await
    }

    pub(super) async fn write(&self, trace: &Trace, before: &Slots, after: &Slots) -> Result<()> {
        if before == after {
            return Ok(());
        }
        match self {
            Self::Ground(w, loc, id) => ground::write(trace, w, loc, id, before, after).await,
            Self::Player(p) => items::write_player(p, before, after).await,
            Self::Ender(p) => items::write_ender(p, before, after).await,
            Self::Container(w, loc, name) => {
                ensure!(
                    tracking::container(w, loc, name).is_some(),
                    "container changed"
                );
                items::write_container(w, loc.xyz, before, after).await
            }
        }
    }
}

pub(super) fn rebase(rt: &mut Runtime, updates: Updates, written: bool) {
    for (store, update) in updates {
        if !rt.clearing.is_empty() {
            rt.clearing.retain(|_, preview| !preview.targets(&store));
        }
        rt.tracker
            .rebase(&store, &update.before, written.then_some(update.after));
    }
}

pub(super) async fn write_all(trace: &Trace, server: &Server, updates: &Updates) -> Result<()> {
    // A disconnected handle can still read back the expected inventory after the save.
    let check_sessions = || -> Result<()> {
        for u in updates.values() {
            if let Endpoint::Player(p) | Endpoint::Ender(p) = &u.live {
                ensure!(
                    same_session(server, p),
                    "player session changed during replay"
                );
            }
        }
        Ok(())
    };
    ensure!(
        !super::custody::cross_player(updates.keys()),
        "cross-player transfer requires custody"
    );
    check_sessions()?;
    // Remove outgoing stacks from every endpoint before crediting any incoming stack.
    // No credits are safe if even one removal fails.
    for u in updates.values() {
        u.live.write(trace, &u.before, &u.cleared).await?;
    }

    // Earlier endpoints may have changed while later debits were awaiting the host.
    for u in updates.values() {
        ensure!(
            u.live.read().await? == u.cleared,
            "inventory changed after debit"
        );
    }
    check_sessions()?;
    for u in updates.values() {
        u.live.write(trace, &u.cleared, &u.after).await?;
    }
    for u in updates.values() {
        ensure!(
            u.live.read().await? == u.after,
            "inventory changed during replay"
        );
    }
    check_sessions()
}
