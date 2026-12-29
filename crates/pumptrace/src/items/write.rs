use super::{Captured, Slots, Stack, busy, containers::writable, player, valid_player_slots};
use crate::events::{loaded, pos};
use anyhow::{Context, Result, bail, ensure};
use pumpkin_plugin_api::{Inventory, ItemStack, Player, World};

/// Check every changed stack in both directions before touching any side of a transfer.
pub async fn validate(before: &Slots, after: &Slots) -> Result<()> {
    ensure!(before.len() == after.len(), "inventory size changed");
    for (slot, (old, new)) in before.iter().zip(after).enumerate() {
        if old != new {
            for stack in old.iter().chain(new) {
                stack
                    .checked()
                    .await
                    .with_context(|| format!("invalid item in slot {slot}"))?;
            }
        }
    }
    Ok(())
}

pub(crate) async fn check_slot(item: Option<&ItemStack>, expected: Option<&Stack>) -> Result<()> {
    match (item, expected) {
        (None, None) => Ok(()),
        (Some(item), Some(stack)) => {
            // Persistent NBT omits transient patches. Never replace a stack that has them.
            ensure!(
                item.get_count().await == stack.count && item.is_similar(stack.decode()?).await,
                "item or components changed"
            );
            Ok(())
        }
        _ => bail!("inventory slot changed"),
    }
}

async fn prepare(
    current: Captured,
    before: &Slots,
    after: &Slots,
) -> Result<Vec<(usize, Option<ItemStack>)>> {
    ensure!(
        current.0.len() == before.len() && before.len() == after.len(),
        "inventory size changed"
    );
    let mut changes = Vec::new();
    for (slot, (old, new)) in before.iter().zip(after).enumerate() {
        if old != new {
            check_slot(current.0[slot].as_ref(), old.as_ref()).await?;
            let item = match new {
                Some(stack) => Some(stack.checked().await?),
                None => None,
            };
            changes.push((slot, item));
        }
    }
    ensure!(
        &current.encode().await? == before,
        "inventory changed before replay"
    );
    changes.sort_by_key(|(_, item)| item.is_some());
    Ok(changes)
}

pub async fn write_player(p: &Player, before: &Slots, after: &Slots) -> Result<()> {
    ensure!(
        valid_player_slots(before, after) && !busy(p),
        "player inventory busy"
    );
    let changes = prepare(player(p), before, after).await?;
    for (slot, item) in changes {
        check_slot(
            p.get_inventory_item(slot as u8).as_ref(),
            before[slot].as_ref(),
        )
        .await?;
        ensure!(!busy(p), "player inventory busy");
        // The indexed setter syncs equipment slots to both Java and Bedrock players.
        p.set_inventory_item(slot as u8, item).await;
    }
    p.get_inventory().sync();
    ensure!(
        !busy(p) && &player(p).encode().await? == after,
        "player inventory verification failed"
    );
    Ok(())
}

async fn write_inventory(
    resolve: impl Fn() -> Option<Inventory>,
    before: &Slots,
    after: &Slots,
) -> Result<()> {
    let live = || {
        resolve()
            .filter(|inv| inv.get_size() as usize == before.len())
            .context("inventory unavailable, resized or in use")
    };
    let snapshot = || -> Result<Captured> { Ok(Captured(live()?.get_all_items())) };
    let changes = prepare(snapshot()?, before, after).await?;
    for (slot, item) in changes {
        check_slot(
            live()?.get_item(slot as u32).as_ref(),
            before[slot].as_ref(),
        )
        .await?;
        live()?.set_item(slot as u32, item).await;
    }
    ensure!(
        &snapshot()?.encode().await? == after,
        "inventory verification failed"
    );
    Ok(())
}

pub async fn write_ender(p: &Player, before: &Slots, after: &Slots) -> Result<()> {
    write_inventory(|| (!busy(p)).then(|| p.get_ender_chest()), before, after).await
}

pub async fn write_container(
    world: &World,
    xyz: [i32; 3],
    before: &Slots,
    after: &Slots,
) -> Result<()> {
    ensure!(loaded(world, xyz), "container is unloaded");
    let name = world.get_block_state(pos(xyz)).block_name;
    write_inventory(|| writable(world, xyz, Some(&name)), before, after).await
}
