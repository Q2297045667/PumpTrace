//! Pumpkin previews a combined list of blocks to move or destroy before the piston runs.
use crate::{
    Trace,
    events::{QUEUE_LIMIT, block_location, loaded, pos},
    filter::Action,
    items::prop,
    now,
    storage::{Change, Edit, Location},
    unique_worlds,
};
use pumpkin_plugin_api::{
    BlockState, Context, EventHandler, EventPriority, EventRef, Server, World,
    block_entity::BlockEntityType,
    common::BlockPos,
    events::{BlockPistonExtendEvent, BlockPistonRetractEvent},
};
use std::{collections::HashMap, fmt::Write};

// Other listeners can replace the host's candidate list.
const MAX_CANDIDATES: usize = 64;

#[derive(Default)]
pub(crate) struct Pistons(HashMap<Location, Stroke>);

struct Stroke {
    time: i64,
    block: String,
    facing: String,
    extend: bool,
    detail: String,
}

impl Stroke {
    fn confirmed(&self, world: &World, at: BlockPos, current: &BlockState) -> bool {
        if prop(current, "facing") != Some(self.facing.as_str()) {
            return false;
        }
        if current.block_name == self.block {
            return prop(current, "extended") == Some(if self.extend { "true" } else { "false" });
        }
        // During retraction the base itself is temporarily a moving piston.
        !self.extend
            && current.block_name == "moving_piston"
            && prop(current, "type")
                == Some(if self.block == "sticky_piston" {
                    "sticky"
                } else {
                    "normal"
                })
            && matches!(world.get_block_entity(at), Some(BlockEntityType::PistonBlockEntity(p))
                if p.is_source() && !p.is_extending())
    }
}

impl Trace {
    pub(crate) fn register_pistons(&self, ctx: &Context) {
        self.listen::<BlockPistonExtendEvent>(ctx, EventPriority::Highest, false);
        self.listen::<BlockPistonRetractEvent>(ctx, EventPriority::Highest, false);
    }

    fn observe_piston(&self, world: &World, at: BlockPos, extend: bool, blocks: &[BlockPos]) {
        let loc = block_location(world, at);
        if !loaded(world, loc.xyz) {
            return;
        }
        let previous = {
            let mut rt = self.lock();
            if rt.replaying_blocks {
                return;
            }
            rt.pistons.0.remove(&loc)
        };
        let state = world.get_block_state(at);
        if let Some(stroke) = previous {
            self.finish_piston(world, loc.clone(), stroke, &state);
        }
        let Some(facing) = prop(&state, "facing") else {
            return;
        };
        if !matches!(state.block_name.as_str(), "piston" | "sticky_piston")
            || prop(&state, "extended") != Some(if extend { "false" } else { "true" })
        {
            return;
        }
        let direction = if extend { "extend" } else { "retract" };
        let mut detail = format!(
            "minecraft:{} {direction} facing={facing} candidates={}",
            state.block_name,
            blocks.len()
        );
        for p in blocks.iter().take(MAX_CANDIDATES) {
            let _ = write!(detail, " [{},{},{}]", p.x, p.y, p.z);
        }
        if blocks.len() > MAX_CANDIDATES {
            detail.push_str(" …");
        }
        let stroke = Stroke {
            time: now(),
            facing: facing.to_owned(),
            block: state.block_name,
            extend,
            detail,
        };
        let mut rt = self.lock();
        if rt.pistons.0.len() < QUEUE_LIMIT {
            rt.pistons.0.insert(loc, stroke);
        } else {
            rt.capture.lost.piston_limit += 1;
        }
    }

    fn finish_piston(&self, world: &World, loc: Location, stroke: Stroke, current: &BlockState) {
        if stroke.confirmed(world, pos(loc.xyz), current) {
            self.lock().capture.enqueue(Edit {
                id: 0,
                time: stroke.time,
                player: "#piston".into(),
                uuid: String::new(),
                loc,
                action: Action::Piston,
                change: Change::Audit(stroke.detail),
                rolled_by: None,
            });
        }
    }

    pub(crate) fn finish_pistons(&self, server: &Server) {
        let pending = std::mem::take(&mut self.lock().pistons.0);
        if pending.is_empty() {
            return;
        }
        let worlds = unique_worlds(server);
        for (loc, stroke) in pending {
            if let Some(world) = worlds.get(&loc.world)
                && loaded(world, loc.xyz)
            {
                let state = world.get_block_state(pos(loc.xyz));
                self.finish_piston(world, loc, stroke, &state);
            } else {
                let mut rt = self.lock();
                rt.capture.lost.unloaded += 1;
            }
        }
    }
}

impl EventHandler<BlockPistonExtendEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, BlockPistonExtendEvent>) {
        if let Ok(e) = event.get()
            && !e.cancelled
        {
            self.observe_piston(&e.target_world, e.block_pos, true, &e.blocks);
        }
    }
}

impl EventHandler<BlockPistonRetractEvent> for Trace {
    async fn handle(&self, _: Server, event: EventRef<'_, BlockPistonRetractEvent>) {
        if let Ok(e) = event.get()
            && !e.cancelled
        {
            self.observe_piston(&e.target_world, e.block_pos, false, &e.blocks);
        }
    }
}
