use super::{Action, Filter, Value};

// Numbered parameters let multiple columns reference the same bounded list.
pub(super) fn bind_list<'a>(
    args: &mut Vec<Value>,
    values: impl Iterator<Item = &'a str>,
) -> String {
    values
        .map(|name| {
            args.push(name.to_ascii_lowercase().into());
            format!("?{}", args.len())
        })
        .collect::<Vec<_>>()
        .join(",")
}

// Player names and environment labels cannot be UUIDs. Avoid an OR
// across two indexes for the common single-identity filters.
pub(super) fn actors<'a>(
    args: &mut Vec<Value>,
    values: impl Iterator<Item = &'a str>,
) -> (String, Option<String>) {
    let (uuids, names): (Vec<_>, Vec<_>) = values.partition(|value| crate::filter::is_uuid(value));
    let mut conditions = Vec::new();
    let mut indexed = None;
    if !names.is_empty() {
        let ids = bind_list(args, names.into_iter());
        conditions.push(format!("lower(player) IN ({ids})"));
        if uuids.is_empty() {
            indexed = Some(ids);
        }
    }
    if !uuids.is_empty() {
        let ids = bind_list(args, uuids.into_iter());
        conditions.push(format!("lower(uuid) IN ({ids})"));
    }
    (conditions.join(" OR "), indexed)
}

pub(super) fn prefixes(sql: &mut String, args: &mut Vec<Value>, prefixes: &[String]) {
    if prefixes.is_empty() {
        return;
    }
    // instr treats '%' and '_' literally. A prefix can start on any sign line.
    sql.push_str(" AND detail IS NOT NULL");
    let mut included = Vec::new();
    for prefix in prefixes {
        let value = prefix
            .strip_prefix('-')
            .unwrap_or(prefix)
            .to_ascii_lowercase();
        let line = format!("\n{value}");
        args.push(value.into());
        args.push(line.into());
        let condition = format!(
            "CASE WHEN action='sign' THEN
                instr(lower(detail), ?{1})>0
                ELSE instr(lower(detail),?{0})=1 END",
            args.len() - 1,
            args.len()
        );
        if prefix.starts_with('-') {
            sql.push_str(&format!(" AND NOT ({condition})"));
        } else {
            included.push(condition);
        }
    }
    if !included.is_empty() {
        sql.push_str(&format!(" AND ({})", included.join(" OR ")));
    }
}

pub(super) fn action_clause(action: Action, player_items: bool) -> &'static str {
    match action {
        Action::Drop => "action IN (?, 'death')",
        Action::Inventory if player_items => {
            "(action IN (?, 'drop','pickup','death') OR (action='container' AND EXISTS(
                SELECT 1 FROM item_slots WHERE edit=edits.id AND personal=1)))"
        }
        Action::Inventory => {
            "(action=? OR (action IN ('container','drop','pickup','death') AND EXISTS(
                SELECT 1 FROM item_slots WHERE edit=edits.id AND personal=1)))"
        }
        Action::Container => {
            "(action=? OR action='hopper' OR (action IN ('drop','pickup') AND
                (block IS NOT NULL OR EXISTS(
                    SELECT 1 FROM item_slots WHERE edit=edits.id AND store_kind='ender'))))"
        }
        _ => "action=?",
    }
}

pub(super) fn direction(
    sql: &mut String,
    positive: bool,
    container_direction: bool,
    player_items: bool,
    blocks: Option<&str>,
    items: Option<&str>,
    bounds: &str,
) {
    // Net each material at one owner. Changing slots in a single inventory is not a transfer.
    // Expand only this edit's slots to avoid a UNION of two full histories on MySQL.
    let name = "CASE WHEN side=1 THEN after_item ELSE before_item END";
    sql.push_str(&format!(
        " AND EXISTS(SELECT 1 FROM item_slots CROSS JOIN
            (SELECT 1 AS side UNION ALL SELECT -1) AS sides
            WHERE edit=edits.id AND {name} IS NOT NULL AND "
    ));
    if container_direction {
        sql.push_str("(container IS NOT NULL OR store_kind='ender')");
        if let Some(ids) = blocks {
            sql.push_str(&format!(" AND container IN ({ids})"));
        }
    } else if player_items {
        sql.push_str("(store_kind='player' OR (action='drop' AND store_kind<>'ground'))");
    } else {
        sql.push_str("store_kind='player'");
    }
    if let Some(ids) = items {
        sql.push_str(&format!(" AND {name} IN ({ids})"));
    }
    if container_direction {
        sql.push_str(bounds);
    }
    let direction = if positive { ">" } else { "<" };
    sql.push_str(&format!(
        " GROUP BY owner,{name}
          HAVING sum(CASE WHEN side=1 THEN after_count ELSE -before_count END){direction}0)"
    ));
}

pub(super) fn bounds(filter: &Filter, include_endpoints: bool, args: &mut Vec<Value>) -> String {
    let mut bounds = String::new();
    if let Some([x, y, z]) = filter.at {
        let r = i64::from(filter.radius.unwrap_or(0));
        if include_endpoints {
            // Filter both indexed coordinate sets before fetching the full transactions.
            // IN returns each edit once even when several of its slots are in range.
            bounds.push_str(
                " AND id IN (SELECT id FROM (
                    SELECT id,world,x,y,z FROM edits
                    UNION ALL
                    SELECT s.edit,e.world,s.x,s.y,s.z FROM item_slots s
                    JOIN edits e ON e.id=s.edit WHERE s.personal=0
                ) AS nearby WHERE 1=1",
            );
            if let Some(world) = &filter.world {
                bounds.push_str(" AND world=?");
                args.push(world.clone().into());
            }
        }
        if r == 0 {
            bounds.push_str(" AND x=? AND y=? AND z=?");
            args.extend([x, y, z].map(Value::from));
        } else {
            bounds.push_str(
                " AND x BETWEEN ? AND ? AND y BETWEEN ? AND ? AND z BETWEEN ? AND ?
                AND (x-?)*(x-?)+(y-?)*(y-?)+(z-?)*(z-?)<=?",
            );
            for center in [x, y, z].map(i64::from) {
                args.extend([Value::from(center - r), Value::from(center + r)]);
            }
            args.extend([x, x, y, y, z, z].map(Value::from));
            args.push((r * r).into());
        }
        if include_endpoints {
            bounds.push(')');
        }
    }

    bounds
}
