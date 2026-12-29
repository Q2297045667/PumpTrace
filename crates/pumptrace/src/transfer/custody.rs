//! The first checkpoint replaces both slots with participant-specific receipts.
//! Until SQL decides delivery, a receipt represents the original contents. After
//! the decision it represents the final contents. Missing receipts never mint items.
use super::{Endpoint, Updates, endpoint::same_session};
use crate::{
    Trace,
    items::{self, Stack},
    storage::Store,
};
use anyhow::{Result, ensure};
use pumpkin_plugin_api::Server;

pub(crate) fn owner(store: &Store) -> Option<&str> {
    match store {
        Store::Player(id) | Store::Ender(id) => Some(id),
        _ => None,
    }
}

pub(super) fn cross_player<'a>(stores: impl Iterator<Item = &'a Store>) -> bool {
    let mut owners = stores.filter_map(owner);
    owners
        .next()
        .is_some_and(|first| owners.any(|id| id != first))
}

pub(super) fn owner_count<'a>(stores: impl Iterator<Item = &'a Store>) -> usize {
    stores
        .filter_map(owner)
        .collect::<std::collections::HashSet<_>>()
        .len()
}

pub(super) enum Decision<'a> {
    Direct(&'a [i64]),
    Replay(i64),
}

pub(super) async fn seal(updates: &mut Updates, token: &str) -> Result<()> {
    ensure!(
        cross_player(updates.keys()),
        "expected multiple participants"
    );
    for (store, u) in updates {
        let id = owner(store).ok_or_else(|| anyhow::anyhow!("not a personal inventory"))?;
        u.cleared.clone_from(&u.before);
        for (slot, (old, new)) in u.before.iter().zip(&u.after).enumerate() {
            if old == new {
                continue;
            }
            ensure!(
                !old.iter().chain(new).any(Stack::is_receipt),
                "nested transfer receipt"
            );
            let marker = Stack::receipt(token, id, slot, matches!(store, Store::Ender(_)));
            marker.checked().await?;
            u.cleared[slot] = Some(marker);
        }
    }
    Ok(())
}

fn sessions(server: &Server, groups: &[Updates]) -> Result<()> {
    for update in groups.iter().flat_map(|g| g.values()) {
        let (Endpoint::Player(p) | Endpoint::Ender(p)) = &update.live else {
            anyhow::bail!("invalid transfer endpoint")
        };
        ensure!(
            same_session(server, p) && !items::busy(p),
            "transfer session changed"
        );
    }
    Ok(())
}

async fn checkpoint(
    trace: &Trace,
    server: &Server,
    groups: &[Updates],
    tokens: &[String],
    deliver: bool,
) -> Result<()> {
    sessions(server, groups)?;
    for u in groups.iter().flat_map(|g| g.values()) {
        let (from, to) = if deliver {
            (&u.cleared, &u.after)
        } else {
            (&u.before, &u.cleared)
        };
        u.live.write(trace, from, to).await?;
    }
    sessions(server, groups)?;
    let snapshot = super::checkpoint::Checkpoint::capture(groups, tokens, deliver).await?;
    sessions(server, groups)?;
    snapshot.save(trace, server).await?;
    for u in groups.iter().flat_map(|g| g.values()) {
        let expected = if deliver { &u.after } else { &u.cleared };
        ensure!(
            &u.live.read().await? == expected,
            "transfer changed during save"
        );
    }
    sessions(server, groups)
}

pub(super) async fn exchange(
    trace: &Trace,
    server: &Server,
    groups: &[Updates],
    tokens: &[String],
    decision: Decision<'_>,
) -> Result<()> {
    ensure!(
        !groups.is_empty() && tokens.len() == groups.len(),
        "invalid transfer group"
    );
    checkpoint(trace, server, groups, tokens, false).await?;
    // Never expose a credit when the decision is unknown, even on a lost COMMIT reply.
    match decision {
        Decision::Direct(ids) => trace.lock().db.commit_transfers(ids)?,
        Decision::Replay(batch) => trace
            .lock()
            .db
            .decide_replay(batch, owner_count(groups[0].keys()))?,
    }
    checkpoint(trace, server, groups, tokens, true).await
}
