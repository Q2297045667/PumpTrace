//! One ground slot per item entity. Runtime IDs and nearby lookalikes are never replay targets.
use crate::{
    Trace,
    events::loaded,
    items::{self, Slots, Stack},
    storage::Location,
    tracking::coordinates,
    world_key,
};
use anyhow::{Context, Result, ensure};
use pumpkin_plugin_api::{Entity, World, uuid};

const REPLAY_PICKUP_DELAY: u8 = 200;

fn lookup(world: &World, loc: &Location, id: uuid::Uuid) -> Result<Option<Entity>> {
    ensure!(
        world_key(world) == loc.world && loaded(world, loc.xyz),
        "ground location unavailable"
    );
    let entity = world.get_entity_by_uuid(id);
    if let Some(e) = &entity {
        let here = coordinates(e.get_position());
        ensure!(
            e.is_valid() && loaded(world, here) && e.get_pickup_delay().is_some(),
            "ground item unavailable"
        );
    }
    Ok(entity)
}

pub async fn read(world: &World, loc: &Location, id: &str) -> Result<Slots> {
    let id = uuid::parse(id).context("invalid ground UUID")?;
    let Some(entity) = lookup(world, loc, id)? else {
        return Ok(vec![None]);
    };
    let item = entity.get_item_stack().context("missing ground stack")?;
    let current = Some(Stack::read(&item).await?);
    // Reject transient changes that cannot survive a persistent NBT round trip.
    items::check_slot(Some(&item), current.as_ref()).await?;
    ensure!(entity.is_valid(), "ground item disappeared");
    Ok(vec![current])
}

pub async fn write(
    trace: &Trace,
    world: &World,
    loc: &Location,
    id: &str,
    before: &Slots,
    after: &Slots,
) -> Result<()> {
    let ([old], [new]) = (before.as_slice(), after.as_slice()) else {
        anyhow::bail!("expected a single ground slot");
    };
    let key = uuid::parse(id).context("invalid ground UUID")?;
    let desired = match new {
        Some(stack) => Some(stack.checked().await?),
        None => None,
    };
    let [x, y, z] = loc.xyz.map(|n| f64::from(n) + 0.5);
    let mut position = (x, y, z);
    match (lookup(world, loc, key)?, old) {
        (Some(entity), Some(stack)) => {
            if let Some(next) = new {
                ensure!(
                    stack.same_item(next),
                    "ground item type or components changed"
                );
            }
            position = entity.get_position();
            items::check_slot(entity.get_item_stack().as_ref(), old.as_ref()).await?;
            ensure!(entity.is_valid(), "ground item disappeared");
            // set_item_stack would overwrite a concurrent partial pickup. Discard first,
            // then check the detached stack for a competing pickup, merge, or hopper.
            entity.remove();
            ensure!(!entity.is_valid(), "ground removal failed");
            items::check_slot(entity.get_item_stack().as_ref(), old.as_ref()).await?;
        }
        (None, None) => {}
        _ => anyhow::bail!("ground item changed before replay"),
    }
    if let Some(item) = desired {
        trace.lock().tracker.spawning = Some(Location {
            world: loc.world.clone(),
            xyz: coordinates(position),
        });
        let entity = world
            .spawn_item_with_uuid(position, item, key, 0.0, 0.0)
            .await;
        trace.lock().tracker.spawning = None;
        let entity = entity.context("ground item spawn cancelled or UUID occupied")?;
        // The host only applies pickup delay to players. Protect the reconstructed
        // UUID from an immediate second merge or hopper pass as well.
        trace.lock().tracker.protect(id, REPLAY_PICKUP_DELAY);
        entity.set_velocity((0.0, 0.0, 0.0));
        ensure!(
            entity.is_valid() && entity.set_pickup_delay(REPLAY_PICKUP_DELAY),
            "ground item spawn failed"
        );
    }
    ensure!(
        &read(world, loc, id).await? == after,
        "ground item verification failed"
    );
    Ok(())
}
