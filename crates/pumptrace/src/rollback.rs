//! Plans bind a preview to the exact records that can be applied.
mod apply;
mod chains;
mod target;

use crate::{
    Trace,
    events::{loaded, pos},
    storage::{Edit, Location, State},
    transfer::Transfer,
    unique_worlds,
};
use anyhow::Result;
use chains::chains;
use pumpkin_plugin_api::{Player, Server, uuid};

pub struct Plan {
    pub visual: bool,
    pub token: String,
    pub expires: i64,
    pub source: Option<i64>,
    pub targets: Targets,
}

pub enum Targets {
    Purge(crate::storage::purge::Purge),
    Blocks(Vec<Target>),
    Items(Transfer),
    Queue(Transfer, String),
    Cancel(i64),
}

pub enum Outcome {
    Purged(usize),
    Applied(i64, usize, Skipped, usize),
    Queued(i64),
    Cancelled(i64),
    Conflict,
}

pub struct Target {
    pub loc: Location,
    pub ids: Vec<i64>,
    pub from: State,
    pub to: State,
    pub drops: Transfer,
}

#[derive(Default)]
pub struct Skipped {
    pub conflict: usize,
    pub unloaded: usize,
    pub unsupported: usize,
}

pub struct Applying<'a>(pub &'a Trace);

impl Drop for Applying<'_> {
    fn drop(&mut self) {
        let mut rt = self.0.lock();
        rt.applying = false;
        rt.replaying_blocks = false;
        rt.tracker.spawning = None;
        rt.tracker.replay.clear();
    }
}

impl Plan {
    pub(crate) fn display(&self, player: Option<&Player>, reset: bool) {
        let (true, Targets::Blocks(targets), Some(p)) = (self.visual, &self.targets, player) else {
            return;
        };
        let world = p.get_world();
        let key = crate::world_key(&world);
        for t in targets {
            // A reset packet cannot restore client-side block entity data.
            if !t.has_sign()
                && !t.has_container()
                && t.loc.world == key
                && loaded(&world, t.loc.xyz)
            {
                if reset {
                    p.reset_block_change(pos(t.loc.xyz));
                } else if let Some(id) = t.to.safe_id() {
                    p.send_block_change(pos(t.loc.xyz), id);
                }
            }
        }
    }
}

impl Trace {
    pub(crate) fn expire_previews(&self, server: &Server, all: bool) {
        let expired = {
            let mut rt = self.lock();
            if rt.plans.is_empty() {
                return;
            }
            let deadline = crate::now();
            rt.plans
                .extract_if(|_, p| all || p.expires <= deadline)
                .collect::<Vec<_>>()
        };
        for (owner, plan) in expired {
            if plan.visual
                && let Some(id) = uuid::parse(&owner)
            {
                plan.display(server.get_player_by_uuid(id).as_ref(), true);
            }
        }
    }

    pub async fn preview(
        &self,
        server: &Server,
        edits: Vec<Edit>,
        source: Option<i64>,
    ) -> Result<(Vec<Target>, Skipped)> {
        let worlds = unique_worlds(server);
        let mut skipped = Skipped::default();
        let mut targets = Vec::new();
        for target in chains(edits, source.is_some(), &mut skipped) {
            if self
                .eligible(
                    &target,
                    source,
                    None,
                    worlds.get(&target.loc.world),
                    &mut skipped,
                )?
                .is_some()
            {
                if target.drops.slots.is_empty()
                    || target.drops.eligible(self, server, source, None).await?
                {
                    targets.push(target);
                } else {
                    skipped.conflict += target.ids.len();
                }
            }
        }
        Ok((targets, skipped))
    }
}
