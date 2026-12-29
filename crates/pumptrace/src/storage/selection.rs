mod predicates;

use super::*;
use predicates::{action_clause, actors, bind_list, bounds, direction, prefixes};

// Both edits and resource_hits carry world and time. Endpoint searches bind
// the world in the coordinate subquery, alongside the slot location.
pub(super) fn scope(
    sql: &mut String,
    args: &mut Vec<Value>,
    filter: &Filter,
    now: i64,
    include_endpoints: bool,
) {
    if !include_endpoints && let Some(world) = &filter.world {
        sql.push_str(" AND world=?");
        args.push(world.clone().into());
    }
    if let Some(age) = filter.min_age {
        sql.push_str(" AND time<=?");
        args.push(now.saturating_sub(age).into());
    }
    if let Some(age) = filter.seconds {
        sql.push_str(" AND time>=?");
        args.push(now.saturating_sub(age).into());
    }
}

impl Journal {
    /// The lookup, aggregate and preview paths must enforce the same filters.
    pub(crate) fn selection(
        filter: &Filter,
        now: i64,
        rollback: bool,
        restore: Option<i64>,
    ) -> Result<(String, Vec<Value>)> {
        ensure!(
            !rollback || !filter.action.is_some_and(Action::read_only),
            "audit history is read-only"
        );
        let mut sql = format!("{SELECT_EDITS} WHERE unconfirmed=0");
        let mut args: Vec<Value> = Vec::new();
        if let Some(id) = restore {
            sql.push_str(" AND rolled_by=?");
            args.push(id.into());
        }
        let container_direction =
            filter.action == Some(Action::Container) && filter.positive.is_some();
        let include_items = !filter.blocks_only && filter.action.map_or(!rollback, Action::items);
        let include_endpoints = filter.at.is_some() && !container_direction && include_items;
        scope(&mut sql, &mut args, filter, now, include_endpoints);
        if let Some(action) = filter.action {
            sql.push_str(" AND ");
            sql.push_str(action_clause(action, filter.player_items));
            args.push(action.as_str().to_owned().into());
        }
        if !filter.sensitive {
            sql.push_str(" AND action NOT IN ('chat','command','sign')");
        }
        if filter.blocks_only || (rollback && filter.action.is_none()) {
            sql.push_str(" AND action IN ('place','break')");
        }
        if rollback {
            sql.push_str(" AND rolled_by IS NULL");
        }
        if filter.inspect {
            // Do not mistake a player's feet, a ground stack, or a mob for a block.
            sql.push_str(" AND block IS NOT NULL");
        }
        let indexed = filter.user.as_deref().and_then(|user| {
            let (included, names) = actors(&mut args, user.split(','));
            sql.push_str(&format!(" AND ({included})"));
            names
        });
        if !filter.exclude_users.is_empty() {
            let (excluded, _) = actors(&mut args, filter.exclude_users.iter().map(String::as_str));
            sql.push_str(&format!(" AND NOT ({excluded})"));
        }
        if !filter.exclude_resources.is_empty() {
            let ids = bind_list(
                &mut args,
                filter.exclude_resources.iter().map(String::as_str),
            );
            sql.push_str(&format!(
                " AND NOT ({})",
                resources::matches(&ids, true, include_items, indexed.as_deref())
            ));
        }
        prefixes(&mut sql, &mut args, &filter.prefixes);
        let blocks = filter
            .block
            .as_deref()
            .map(|s| bind_list(&mut args, s.split(',')));
        if !container_direction && let Some(ids) = &blocks {
            sql.push_str(&format!(
                " AND {}",
                resources::matches(ids, true, false, indexed.as_deref())
            ));
        }
        let items = filter
            .item
            .as_deref()
            .map(|s| bind_list(&mut args, s.split(',')));
        let bounds = bounds(filter, include_endpoints, &mut args);
        if let (Some(Action::Session), Some(positive)) = (filter.action, filter.positive) {
            sql.push_str(if positive {
                " AND detail='login'"
            } else {
                " AND detail='logout'"
            });
        } else if let Some(positive) = filter.positive {
            direction(
                &mut sql,
                positive,
                container_direction,
                filter.player_items,
                blocks.as_deref(),
                items.as_deref(),
                &bounds,
            );
        } else if let Some(ids) = items {
            let include_blocks = filter.action.is_none() && filter.block.is_none();
            sql.push_str(&format!(
                " AND {}",
                resources::matches(&ids, include_blocks, true, indexed.as_deref())
            ));
        }
        if !container_direction {
            sql.push_str(&bounds);
        }
        Ok((sql, args))
    }
}
