//! Snapshot candidates before mutation. The shared capture queue checks their actual final states.
use super::QUEUE_LIMIT;
use crate::{Trace, filter::Action, warn};
use pumpkin_plugin_api::{
    Context, EventHandler, EventPriority, EventRef, Server, World, common::BlockPos, events,
};
use std::collections::HashSet;

impl Trace {
    fn observe_explosion(&self, world: &World, blocks: Vec<BlockPos>, cause: &'static str) {
        // Other listeners can replace Pumpkin's unique ray-march results.
        if blocks.len() > QUEUE_LIMIT {
            let excess = blocks.len() - QUEUE_LIMIT;
            let mut rt = self.lock();
            rt.capture.lost.explosion_limit += excess;
            drop(rt);
            warn(format!(
                "explosion exceeds history queue, skipped {excess} candidates"
            ));
        }
        let mut seen = HashSet::with_capacity(blocks.len().min(QUEUE_LIMIT));
        for at in blocks.into_iter().take(QUEUE_LIMIT) {
            if seen.insert([at.x, at.y, at.z]) {
                self.observe_environment(world, at, Action::Explosion, cause, None);
            }
        }
    }
}

// Read-only notifications run after all handlers that can cancel or change a candidate.
macro_rules! listeners {
    ($($kind:ident => |$trace:ident, $e:ident| $body:block)+) => {
        impl Trace {
            pub fn register_environment(&self, ctx: &Context) {
                $(self.listen::<events::$kind>(ctx, EventPriority::Highest, false);)+
            }
        }

        $(impl EventHandler<events::$kind> for Trace {
            async fn handle(&self, _: Server, event: EventRef<'_, events::$kind>) {
                let Ok($e) = event.get() else {
                    warn(concat!("could not read ", stringify!($kind)));
                    return;
                };
                if $e.cancelled || self.lock().replaying_blocks {
                    return;
                }
                let $trace = self;
                $body
            }
        })+
    };
}

listeners! {
    PlayerBucketEmptyEvent => |trace,e| {
        trace.bucket(&e.target_world,e.block_pos,&e.player,Action::Place);
    }
    PlayerBucketFillEvent => |trace,e| {
        trace.bucket(&e.target_world,e.block_pos,&e.player,Action::Break);
    }
    EntityExplodeEvent => |trace, e| {
        trace.observe_explosion(&e.target_world, e.affected_blocks, "#entity_explosion");
    }
    BlockExplodeEvent => |trace, e| {
        trace.observe_explosion(&e.target_world, e.affected_blocks, "#block_explosion");
    }
    BlockGrowEvent => |trace, e| {
        trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#grow", Some(e.new_state_id));
    }
    BlockSpreadEvent => |trace, e| {
        trace.observe_environment(&e.target_world, e.target_pos, Action::Natural, "#spread", Some(e.new_state_id));
    }
    BlockBurnEvent => |trace, e| {
        trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#burn", None);
    }
    BlockFromToEvent => |trace, e| {
        // Pumpkin currently reports the destination in both fields, so no source attribution.
        trace.observe_environment(&e.target_world, e.to_pos, Action::Natural, "#flow", None);
    }
    BlockFormEvent => |trace, e| {
        trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#form", None);
    }
    EntityBlockFormEvent => |trace, e| {
        trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#entity_form", Some(e.new_state_id));
    }
    BlockFadeEvent => |trace, e| {
        trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#fade", None);
    }
    FluidLevelChangeEvent => |trace, e| {
        trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#flow", Some(e.new_state_id));
    }
    BlockDestroyEvent => |trace, e| {
        trace.destroy(&e.target_world, e.block_pos, &e.block, e.should_drop);
    }
    LeavesDecayEvent => |trace, e| {
        trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#decay", None);
    }
    MoistureChangeEvent => |trace, e| {
        trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#moisture", None);
    }
    CauldronLevelChangeEvent => |trace, e| {
        if e.reason == "NaturalFill" {
            trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#cauldron", None);
        }
    }
    BlockFertilizeEvent => |trace, e| {
        // BlockRegistry::bone_meal supplies the origin and an empty changed_blocks list.
        trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#fertilize", None);
    }
    SpongeAbsorbEvent => |trace, e| {
        trace.observe_environment(&e.target_world, e.block_pos, Action::Natural, "#sponge", None);
    }
}
