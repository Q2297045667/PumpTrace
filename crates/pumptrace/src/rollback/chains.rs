use super::{Skipped, Target};
use crate::{
    storage::{Change, Edit, Location, Loot, State},
    transfer::Transfer,
};
use std::collections::HashMap;

/// Collapse consecutive edits into one write per position, without placing intermediate blocks.
pub(super) fn chains(edits: Vec<Edit>, restore: bool, skipped: &mut Skipped) -> Vec<Target> {
    let mut groups = HashMap::<Location, Vec<(i64, State, State, Loot)>>::new();
    for edit in edits {
        if let Change::Block {
            before,
            after,
            loot,
            ..
        } = edit.change
        {
            groups
                .entry(edit.loc)
                .or_default()
                .push((edit.id, before, after, loot));
        }
    }
    let mut targets = Vec::new();
    for (loc, group) in groups {
        let Some(newest) = group.first() else {
            continue;
        };
        let Some(oldest) = group.last() else { continue };
        if !group.windows(2).all(|pair| pair[0].1 == pair[1].2) {
            skipped.conflict += group.len();
            continue;
        }
        // Never mark a container as reversible just because it was both placed and broken.
        if group.iter().skip(1).any(|e| e.2.safe_id().is_none()) {
            skipped.unsupported += group.len();
            continue;
        }
        let mut from = newest.2.clone();
        let mut to = oldest.1.clone();
        if restore {
            std::mem::swap(&mut from, &mut to);
        }
        // Never take loot for an intermediate block that will not be put back.
        if group
            .iter()
            .rev()
            .skip(1)
            .any(|e| !matches!(e.3, Loot::None))
            || (from == to && !matches!(oldest.3, Loot::None))
        {
            skipped.unsupported += group.len();
            continue;
        }
        let ids: Vec<_> = group.iter().map(|e| e.0).collect();
        let Some(drops) =
            Transfer::block_drops(&loc, group.into_iter().map(|e| (e.0, e.3)), restore)
        else {
            skipped.unsupported += ids.len();
            continue;
        };
        targets.push(Target {
            loc,
            from,
            to,
            ids,
            drops,
        });
    }
    targets.sort_unstable_by_key(|target| target.ids[0]);
    if !restore {
        targets.reverse()
    }
    targets
}
