use super::{
    Action, Filter, INVALID, is_uuid, material, seconds,
    values::{actor, list, name_char, number, resource, terms},
};
use std::collections::BTreeSet;

const MAX_VALUE: usize = 256;

impl Filter {
    pub fn parse(input: &str, rollback: bool) -> Result<Self, &'static str> {
        let mut filter = Self::default();
        let mut seen = BTreeSet::new();
        let mut tokens = input.split_whitespace().peekable();
        while let Some(token) = tokens.next() {
            let (key, value) = token.split_once(':').ok_or(INVALID)?;
            if !seen.insert(key) || value.is_empty() || value.len() > MAX_VALUE {
                return Err(INVALID);
            }
            match key {
                "u" => {
                    filter.user = Some(list(value, actor)?);
                }
                "t" => {
                    if let Some((first, last)) = value.split_once('-') {
                        let first = seconds(first).ok_or("filter.time")?;
                        let last = seconds(last).ok_or("filter.time")?;
                        if first == last {
                            return Err("filter.time");
                        }
                        filter.min_age = Some(first.min(last));
                        filter.seconds = Some(first.max(last));
                    } else {
                        filter.seconds = Some(seconds(value).ok_or("filter.time")?);
                    }
                }
                "r" => {
                    filter.radius =
                        Some(number(value).filter(|&n| n <= 128).ok_or("filter.radius")? as i32);
                }
                "a" => {
                    let (name, positive) = match value.as_bytes()[0] {
                        b'+' => (&value[1..], Some(true)),
                        b'-' => (&value[1..], Some(false)),
                        _ => (value, None),
                    };
                    if name == "block" {
                        filter.blocks_only = true;
                        filter.action =
                            positive.map(|place| if place { Action::Place } else { Action::Break });
                    } else {
                        if positive.is_some()
                            && !matches!(name, "inventory" | "container" | "session" | "item")
                        {
                            return Err(INVALID);
                        }
                        filter.positive = positive;
                        filter.player_items = name == "item";
                        filter.action = Some(match name {
                            "click" => Action::Interact,
                            "item" => Action::Inventory,
                            _ => Action::parse(name).ok_or(INVALID)?,
                        });
                    }
                }
                "b" => filter.block = Some(list(value, material)?),
                "i" => filter.item = Some(list(value, material)?),
                "e" => {
                    for part in terms(value)? {
                        if let Some(user) = part.strip_prefix("u:") {
                            filter.exclude_users.push(actor(user).ok_or(INVALID)?);
                        } else if !is_uuid(part)
                            && let Some(name) = material(part)
                        {
                            filter.exclude_resources.push(name);
                        } else {
                            filter.exclude_users.push(actor(part).ok_or(INVALID)?);
                        }
                    }
                }
                "f" => {
                    let mut value = value.to_owned();
                    while let Some(word) = tokens.next_if(|word| !word.contains(':')) {
                        if value.len() + word.len() + 1 > MAX_VALUE {
                            return Err(INVALID);
                        }
                        value.push(' ');
                        value.push_str(word);
                    }
                    for prefix in terms(&value)? {
                        if prefix == "-" {
                            return Err(INVALID);
                        }
                        filter.prefixes.push(prefix.to_owned());
                    }
                }
                "w" if resource(value)
                    || value.chars().all(name_char)
                    || value.split_once('@').is_some_and(|(name, dimension)| {
                        !name.is_empty() && name.chars().all(name_char) && resource(dimension)
                    }) =>
                {
                    filter.world = Some(value.into())
                }
                "at" => {
                    let mut parts = value.split(',');
                    let mut pos = [0; 3];
                    for axis in &mut pos {
                        *axis = parts.next().ok_or(INVALID)?.parse().map_err(|_| INVALID)?;
                    }
                    if parts.next().is_some() {
                        return Err(INVALID);
                    }
                    filter.at = Some(pos);
                }
                "p" if rollback => return Err("filter.page"),
                "p" => {
                    filter.page = number(value)
                        .filter(|n| (1..=1000).contains(n))
                        .ok_or("filter.page")?
                }
                _ => return Err(INVALID),
            }
        }
        filter.validate(rollback)
    }
}
