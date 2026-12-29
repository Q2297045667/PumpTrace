use super::Boundary;
use crate::{
    Trace,
    events::{loaded, pos},
    items, player_id,
    storage::{Location, State, Store},
    world_key,
};
use pumpkin_plugin_api::{Player, Server, World, common::BlockPos, uuid};

pub(super) fn physical(world: &World, at: BlockPos) -> Vec<Store> {
    items::containers(world, [at.x, at.y, at.z])
        .into_iter()
        .map(|xyz| {
            let name = State::snapshot(&world.get_block_state(pos(xyz))).name;
            Store::Container(
                Location {
                    world: world_key(world),
                    xyz,
                },
                name,
            )
        })
        .collect()
}

pub fn container(world: &World, loc: &Location, name: &str) -> Option<items::Captured> {
    if world_key(world) != loc.world
        || !loaded(world, loc.xyz)
        || State::snapshot(&world.get_block_state(pos(loc.xyz))).name != name
    {
        return None;
    }
    items::container(world, loc.xyz)
}

impl Trace {
    pub(super) async fn track_click(&self, server: &Server, p: &Player, stores: &[Store]) -> bool {
        let id = player_id(p);
        if self.lock().tracker.replaying(&id, stores) {
            return false;
        }
        self.finish_viewers(server, stores, &id).await;
        self.sample_player(p, Boundary::Click(stores)).await;
        !self.lock().tracker.replaying(&id, stores)
    }

    pub(crate) async fn allow_direct_use(
        &self,
        server: &Server,
        p: &Player,
        at: BlockPos,
        block: &str,
    ) -> bool {
        let block = block.strip_prefix("minecraft:").unwrap_or(block);
        let shelf = block.ends_with("_shelf");
        if !shelf && !matches!(block, "jukebox" | "chiseled_bookshelf") {
            return true;
        }
        let world = p.get_world();
        let mut stores = physical(&world, at);
        if stores.is_empty() {
            return true;
        }
        if shelf {
            // A powered shelf may exchange the hotbar with up to three connected shelves.
            const MAX_SHELVES: i32 = 3;
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                for offset in 1..MAX_SHELVES {
                    let adjacent = BlockPos {
                        x: at.x + offset * dx,
                        y: at.y,
                        z: at.z + offset * dz,
                    };
                    if !loaded(&world, [adjacent.x, at.y, adjacent.z])
                        || !world
                            .get_block_state(adjacent)
                            .block_name
                            .ends_with("_shelf")
                    {
                        break;
                    }
                    stores.extend(physical(&world, adjacent));
                }
            }
        }
        self.track_click(server, p, &stores).await
    }

    pub(super) async fn finish_viewers(&self, server: &Server, stores: &[Store], except: &str) {
        if stores.is_empty() {
            return;
        }
        self.finish_automatic(server, Some(stores)).await;
        let others = self
            .lock()
            .tracker
            .players
            .iter()
            .filter(|(id, w)| {
                id.as_str() != except
                    && (w.dirty || w.passive)
                    && stores.iter().any(|s| w.before.contains_key(s))
            })
            .filter_map(|(id, _)| uuid::parse(id))
            .collect::<Vec<_>>();
        for id in others {
            if let Some(p) = server.get_player_by_uuid(id) {
                self.sample_player(&p, Boundary::Flush).await;
            }
        }
    }
}
