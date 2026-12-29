use super::Drops;
use crate::{
    Trace,
    items::Stack,
    storage::{Delta, Location},
    unique_worlds,
};
use pumpkin_plugin_api::{Server, World, uuid};

// Spawn notifications run before insertion. Resolve runtime IDs afterwards,
// never by searching for similar stacks nearby. Explosions can pool several
// blocks' loot into a single stack, in which case no individual match is safe.
async fn match_drops(
    world: &World,
    loc: &Location,
    mut expected: Vec<Stack>,
    spawned: Vec<i32>,
) -> Option<Vec<Delta>> {
    let mut slots = Vec::new();
    for runtime in spawned {
        let entity = world.get_entity_by_id(runtime)?;
        entity.get_pickup_delay()?;
        let handle = entity.get_item_stack()?;
        let stack = Stack::read(&handle).await.ok()?;
        let at = expected.iter().position(|s| *s == stack)?;
        expected.swap_remove(at);
        let id = uuid::to_string(entity.get_uuid());
        let drop = Delta::ground(id, loc.xyz, None, Some(stack));
        if !entity.is_valid() || slots.iter().any(|d: &Delta| d.store == drop.store) {
            return None;
        }
        slots.push(drop);
    }
    expected.is_empty().then_some(slots)
}

impl Trace {
    pub(crate) async fn settle_drops(&self, server: &Server, ids: Option<&[i32]>) {
        let pending = {
            let mut rt = self.lock();
            let mut pending = Vec::new();
            for (loc, p) in &mut rt.capture.pending {
                // Capture a live stack immediately before any transfer. Otherwise
                // let concurrent natural updates finish inserting their entities.
                if let Drops::Watching { expected, spawned } = &p.drops
                    && ids.map_or(expected.len() == spawned.len(), |ids| {
                        spawned.iter().any(|id| ids.contains(id))
                    })
                    && let Drops::Watching { expected, spawned } =
                        std::mem::replace(&mut p.drops, Drops::Resolving)
                {
                    pending.push((loc.clone(), p.order, expected, spawned));
                }
            }
            pending
        };
        if pending.is_empty() {
            return;
        }
        let worlds = unique_worlds(server);
        for (loc, order, expected, spawned) in pending {
            let Some(world) = worlds.get(&loc.world) else {
                continue;
            };
            // EntitySpawnEvent runs before insertion. Only retry those exact
            // runtime IDs, never a failed stack match or an observed transfer.
            let result = if ids.is_none()
                && spawned
                    .iter()
                    .any(|id| world.get_entity_by_id(*id).is_none())
            {
                Drops::Watching { expected, spawned }
            } else {
                match_drops(world, &loc, expected, spawned)
                    .await
                    .map_or(Drops::Unresolved, Drops::Linked)
            };
            if let Some(p) = self.lock().capture.pending.get_mut(&loc)
                && p.order == order
                && matches!(p.drops, Drops::Resolving)
            {
                p.drops = result;
            }
        }
    }
}
