//! One search row per resource and transaction, regardless of how many slots
//! changed. The two bits distinguish block/container matches from item matches.
use super::*;
use std::collections::BTreeMap;

pub(super) const BLOCK: i32 = 1;
pub(super) const ITEM: i32 = 2;
const STAGED: i32 = 2;

pub(super) fn index(
    tx: &database::Transaction<'_>,
    edits: &mut Insert<'_>,
    hits: &mut Insert<'_>,
    edit: i64,
    entry: &Edit,
    names: BTreeMap<&str, i32>,
    staged: bool,
) -> Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    let visibility = if staged {
        STAGED
    } else {
        i32::from(matches!(
            entry.action,
            Action::Chat | Action::Command | Action::Sign
        ))
    };
    let actor = entry.player.to_ascii_lowercase();
    for (name, kind) in names {
        hits.push(database::values![
            edit,
            name,
            actor,
            entry.loc.world,
            entry.time,
            kind,
            visibility
        ]);
        hits.flush_children(tx, edits)?;
    }
    Ok(())
}

pub(super) fn confirm(tx: &database::Transaction<'_>, id: i64) -> Result<()> {
    ensure!(
        tx.execute(
            "UPDATE resource_hits SET visibility=0 WHERE edit=? AND visibility=?",
            params![id, STAGED],
        )? > 0,
        "missing staged resource index"
    );
    Ok(())
}

pub(super) fn matches(ids: &str, blocks: bool, items: bool, actors: Option<&str>) -> String {
    let role = if !items {
        format!(" AND kind<>{ITEM}")
    } else if !blocks {
        format!(" AND kind<>{BLOCK}")
    } else {
        String::new()
    };
    // Filter the index before joining wide history rows, including in summaries.
    let actor = actors
        .map(|names| format!(" AND actor IN ({names})"))
        .unwrap_or_default();
    format!("id IN (SELECT edit FROM resource_hits WHERE resource IN ({ids}){role}{actor})")
}

// A single key is unique per edit. Select and page its IDs before fetching any
// payloads. More complex predicates and all mutations use the full selection.
pub(super) fn lookup(
    filter: &Filter,
    now: i64,
    postgres_count: bool,
) -> Option<(String, Vec<Value>)> {
    let Filter {
        item,
        block,
        user,
        world: _,
        seconds: _,
        min_age: _,
        sensitive,
        page: _,
        action: None,
        at: None,
        radius: None,
        positive: None,
        blocks_only: false,
        player_items: false,
        inspect: false,
        exclude_users,
        exclude_resources,
        prefixes,
    } = filter
    else {
        return None;
    };
    if !exclude_users.is_empty() || !exclude_resources.is_empty() || !prefixes.is_empty() {
        return None;
    }
    let name = match (item, block) {
        (Some(name), None) | (None, Some(name)) if !name.contains(',') => name,
        _ => return None,
    };
    // For a covered actor count the same index wins for common and rare
    // resources. An InitPlan lets PostgreSQL reuse that plan across bindings.
    // Keep value-specific estimates for pages, heap filters and global scans.
    let resource = if postgres_count
        && user.is_some()
        && block.is_none()
        && filter.world.is_none()
        && filter.seconds.is_none()
        && filter.min_age.is_none()
    {
        "(SELECT ?)"
    } else {
        "?"
    };
    let mut sql =
        format!("SELECT edit FROM resource_hits WHERE resource={resource} AND visibility<=?");
    let mut args = vec![
        name.to_ascii_lowercase().into(),
        i32::from(*sensitive).into(),
    ];
    if block.is_some() {
        sql.push_str(&format!(" AND kind<>{ITEM}"));
    }
    if let Some(list) = user {
        if list.split(',').any(crate::filter::is_uuid) {
            return None;
        }
        let before = args.len();
        args.extend(list.split(',').map(|s| Value::Text(s.to_ascii_lowercase())));
        sql.push_str(&format!(
            " AND actor IN ({})",
            placeholders(args.len() - before)
        ));
    }
    selection::scope(&mut sql, &mut args, filter, now, false);
    Some((sql, args))
}
