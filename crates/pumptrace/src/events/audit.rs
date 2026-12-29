//! Player and entity history. Sign changes are verified against the block entity at tick end.

use crate::{
    Trace,
    filter::Action,
    now, player_id,
    storage::{Change, Edit, Location},
};
use entities::{Hit, Spawn};
pub(crate) use players::line;
use pumpkin_plugin_api::{Context, Entity, EntityType, Player, Server, uuid};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
};

// WIT exposes entity and damage kinds as generated enums, without a registry-name accessor.
fn kind(value: impl std::fmt::Debug) -> String {
    let value = format!("{value:?}");
    let mut result = String::new();
    for c in value.rsplit("::").next().unwrap_or_default().chars() {
        if c.is_ascii_uppercase() && !result.is_empty() {
            result.push('_');
        }
        result.push(c.to_ascii_lowercase());
    }
    result
}

fn describe(server: &Server, entity: &Entity) -> String {
    let id = entity.get_uuid();
    let ty = entity.get_type();
    let mut label = format!("minecraft:{}", kind(ty));
    if ty == EntityType::Player
        && let Some(player) = server.get_player_by_uuid(id)
    {
        label.push(' ');
        label.push_str(&player.get_name());
    }
    format!("{label} {}", uuid::to_string(id))
}

// The SDK's WIT UUID has no Eq or Hash implementation.
fn uuid_key(id: uuid::Uuid) -> (u64, u64) {
    (id.high, id.low)
}

#[derive(Default)]
struct Observations {
    spawns: HashMap<i32, Spawn>,
    sessions: HashMap<(u64, u64), u32>,
    hits: HashMap<i32, Hit>,
    blocks: HashSet<(u32, Location)>,
    entities: HashSet<(u32, i32)>,
}

#[derive(Clone)]
struct Audit {
    trace: Trace,
    state: Arc<Mutex<Observations>>,
}

impl Audit {
    fn lock(&self) -> MutexGuard<'_, Observations> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Trace {
    pub(crate) fn audit_record(
        &self,
        player: Option<&Player>,
        loc: Location,
        action: Action,
        detail: String,
    ) {
        let (uuid, player) = player.map_or_else(
            || (String::new(), "#server".into()),
            |p| (player_id(p), p.get_name()),
        );
        self.lock().capture.enqueue(Edit {
            id: 0,
            time: now(),
            player,
            uuid,
            loc,
            action,
            change: Change::Audit(detail),
            rolled_by: None,
        });
    }

    pub fn register_audit(&self, ctx: &Context) {
        let audit = Audit {
            trace: self.clone(),
            state: Arc::default(),
        };
        players::register(ctx, &audit);
        entities::register(ctx, &audit);
    }
}

// Keep the list of registered events next to each notification handler.
macro_rules! listeners {
    ($($kind:ident => |$audit:ident, $server:pat, $e:ident| $body:block)+) => {
        use pumpkin_plugin_api::{Context,EventHandler,EventPriority,EventRef,Server,events};
        use super::Audit;

        pub(super) fn register(ctx: &Context, audit: &Audit) {
            $(ctx.register_event_handler::<events::$kind, _>(
                audit.clone(), EventPriority::Highest, false,
            );)+
        }
        $(impl EventHandler<events::$kind> for Audit {
            async fn handle(&self, $server: Server, event: EventRef<'_, events::$kind>) {
                let Ok($e) = event.get() else { return };
                let $audit = self;
                $body
            }
        })+
    };
}

mod entities;
mod players;
