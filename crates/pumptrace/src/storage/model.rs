use super::{Action, MAX_DELTAS, Stack};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, Hash, PartialEq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Location {
    pub world: String,
    pub xyz: [i32; 3],
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub name: String,
    pub props: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<Box<[Content]>>,
}

/// An audit summary only. A nonempty list cannot authorize recreating items.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Content {
    pub slot: u8,
    pub name: String,
    pub count: u8,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Store {
    Player(String),
    Ender(String),
    Container(Location, String),
    Ground(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Delta {
    pub ground_xyz: Option<[i32; 3]>,
    pub store: Store,
    pub slot: usize,
    pub before: Option<Stack>,
    pub after: Option<Stack>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub enum Loot {
    #[default]
    None,
    Unresolved,
    Linked(Vec<Delta>),
}

impl Loot {
    pub(super) fn checked_count(&self, xyz: [i32; 3]) -> Result<i64> {
        let drops = match self {
            Self::None => return Ok(0),
            Self::Unresolved => return Ok(-1),
            Self::Linked(drops) => drops,
        };
        ensure!(
            (1..=MAX_DELTAS).contains(&drops.len()),
            "invalid block loot count"
        );
        for d in drops {
            ensure!(
                matches!(&d.store, Store::Ground(id) if crate::filter::is_uuid(id)
                    && !id.bytes().any(|b| b.is_ascii_uppercase()))
                    && d.slot == 0
                    && d.ground_xyz == Some(xyz)
                    && d.before.is_none()
                    && d.after
                        .as_ref()
                        .is_some_and(|s| s.count > 0 && !s.name.is_empty()),
                "invalid block drop"
            );
        }
        Ok(i64::try_from(drops.len())?)
    }
}

#[derive(Serialize, Deserialize)]
pub enum Change {
    Audit(String),
    Block {
        before: State,
        after: State,
        detail: Option<String>,
        loot: Loot,
    },
    Items(Vec<Delta>),
}

#[derive(Serialize, Deserialize)]
pub struct Edit {
    pub id: i64,
    pub time: i64,
    pub player: String,
    pub uuid: String,
    pub loc: Location,
    pub action: Action,
    pub change: Change,
    pub rolled_by: Option<i64>,
}

pub struct Batch {
    pub id: i64,
    pub time: i64,
    pub operator: String,
    pub source: Option<i64>,
    pub done: i64,
    pub skipped: i64,
    pub pending: i64,
    pub queued: bool,
}
