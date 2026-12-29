mod batches;
mod filters;
pub(super) mod history;
mod loot;
mod reports;

use super::*;

pub(super) fn place(player: &str, xyz: [i32; 3]) -> Edit {
    Edit {
        id: 0,
        time: 100,
        player: player.into(),
        uuid: player.into(),
        loc: Location {
            world: "overworld".into(),
            xyz,
        },
        action: Action::Place,
        change: Change::Block {
            detail: None,
            loot: Loot::None,
            before: State {
                name: "minecraft:air".into(),
                props: vec![],
                sign: None,
                container: None,
            },
            after: State {
                name: "minecraft:stone".into(),
                props: vec![],
                sign: None,
                container: None,
            },
        },
        rolled_by: None,
    }
}

fn sign(xyz: [i32; 3], name: &str, text: &str) -> Edit {
    let mut edit = place("Alex", xyz);
    edit.action = Action::Sign;
    if let Change::Block {
        before,
        after,
        detail,
        ..
    } = &mut edit.change
    {
        before.name = name.into();
        after.name = name.into();
        before.sign = Some(vec![1]);
        after.sign = Some(vec![2]);
        *detail = Some(text.into());
    }
    edit
}

fn stack(name: &str, count: u8) -> Result<Stack> {
    Ok(serde_json::from_value(
        serde_json::json!({"name": name, "count": count}),
    )?)
}

pub(super) fn transfer(loc: &Location, from: &Store, to: &Store) -> Result<Edit> {
    let stack = stack("minecraft:apple", 3)?;
    Ok(Edit {
        loc: loc.clone(),
        action: Action::Container,
        change: Change::Items(vec![
            Delta {
                ground_xyz: matches!(from, Store::Ground(_)).then_some(loc.xyz),
                store: from.clone(),
                slot: usize::from(!matches!(from, Store::Ground(_))),
                before: Some(stack.clone()),
                after: None,
            },
            Delta {
                ground_xyz: matches!(to, Store::Ground(_)).then_some(loc.xyz),
                store: to.clone(),
                slot: 0,
                before: None,
                after: Some(stack),
            },
        ]),
        ..place("Alex", loc.xyz)
    })
}

pub(super) fn matching(db: &Journal, input: &str, sensitive: bool) -> Result<Vec<i64>> {
    let mut filter = Filter::parse(input, false).map_err(anyhow::Error::msg)?;
    filter.sensitive = sensitive;
    Ok(db
        .select(&filter, 160, 10, false, None)?
        .iter()
        .map(|row| row.id)
        .collect())
}
