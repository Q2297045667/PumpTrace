//! Encode and validate the paired item slot rows belonging to a single edit.
use super::*;
use resources::{BLOCK, ITEM};
use std::collections::BTreeMap;

pub(super) fn push<'a>(
    slots: &mut Insert<'_>,
    edit: i64,
    loc: &Location,
    delta: &'a Delta,
    names: &mut BTreeMap<&'a str, i32>,
) -> Result<()> {
    let (container, [x, y, z], kind, personal) = match &delta.store {
        Store::Container(container, name) => {
            ensure!(container.world == loc.world, "container world mismatch");
            (Some(name), container.xyz, "container", false)
        }
        Store::Ground(_) => {
            ensure!(delta.slot == 0, "invalid item entity slot");
            (
                None,
                delta
                    .ground_xyz
                    .ok_or_else(|| anyhow::anyhow!("missing ground position"))?,
                "ground",
                false,
            )
        }
        Store::Player(_) => (None, loc.xyz, "player", true),
        Store::Ender(_) => (None, loc.xyz, "ender", true),
    };
    if let Some(name) = container {
        *names.entry(name.as_str()).or_default() |= BLOCK;
    }
    let before = delta.before.as_ref();
    let after = delta.after.as_ref();
    for stack in [before, after].into_iter().flatten() {
        *names.entry(stack.name.as_str()).or_default() |= ITEM;
    }
    slots.push(database::values![
        edit,
        serde_json::to_string(&delta.store)?,
        container,
        personal,
        i64::try_from(delta.slot)?,
        x,
        y,
        z,
        before.map(|v| &v.name),
        after.map(|v| &v.name),
        before.map(serde_json::to_string).transpose()?,
        after.map(serde_json::to_string).transpose()?,
        kind,
        before.map(|s| i64::from(s.count)),
        after.map(|s| i64::from(s.count))
    ]);

    Ok(())
}

pub(super) fn deltas(
    slots: &mut HashMap<i64, Vec<Row>>,
    id: i64,
    bytes: &mut usize,
) -> Result<Vec<Delta>> {
    let mut deltas = Vec::new();
    for row in slots.remove(&id).unwrap_or_default() {
        ensure!(deltas.len() < MAX_DELTAS, "too many slots in a transaction");
        let owner = row.text(0)?;
        let before = row.optional(2)?;
        let after = row.optional(3)?;
        *bytes += owner.len() + before.map_or(0, str::len) + after.map_or(0, str::len);
        ensure!(*bytes <= MAX_QUERY_BYTES, "item query exceeds 8 MiB");
        let store = serde_json::from_str(owner)?;
        let before: Option<Stack> = before.map(serde_json::from_str).transpose()?;
        let after: Option<Stack> = after.map(serde_json::from_str).transpose()?;
        let ground_xyz = if matches!(store, Store::Ground(_)) {
            ensure!(
                serde_json::to_string(&store)? == owner
                    && row.optional(7)?.is_none()
                    && row.get::<i64>(8)? == 0
                    && row.optional(9)? == before.as_ref().map(|s| s.name.as_str())
                    && row.optional(10)? == after.as_ref().map(|s| s.name.as_str()),
                "invalid ground item index"
            );
            Some([row.get(4)?, row.get(5)?, row.get(6)?])
        } else {
            None
        };
        deltas.push(Delta {
            ground_xyz,
            store,
            slot: usize::try_from(row.get::<i64>(1)?)?,
            before,
            after,
        });
    }
    Ok(deltas)
}
