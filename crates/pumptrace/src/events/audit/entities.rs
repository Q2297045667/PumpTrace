use super::{describe, kind, uuid_key};
use crate::{events::QUEUE_LIMIT, filter::Action, storage::Location, tracking::location_at};
use pumpkin_plugin_api::{DamageType, Entity, Player, common::BlockPos, uuid};

pub(super) struct Hit {
    cause: DamageType,
    source: Option<(i32, Option<uuid::Uuid>)>,
}

impl Audit {
    fn death(&self, server: &Server, id: i32) {
        let hit = self.lock().hits.remove(&id);
        let Some((world, victim)) = server
            .get_all_worlds()
            .into_iter()
            .find_map(|w| w.get_entity_by_id(id).map(|victim| (w, victim)))
        else {
            return;
        };
        let mut detail = describe(server, &victim);
        let mut player = None;
        if let Some(hit) = hit {
            detail.push_str(" · ");
            detail.push_str(&kind(hit.cause));
            if let Some((direct, owner)) = hit.source {
                let source = world.get_entity_by_id(direct);
                let actor = owner.or_else(|| source.as_ref().map(Entity::get_uuid));
                player = actor.and_then(|uid| server.get_player_by_uuid(uid));
                if let Some(source) = source
                    && (player.is_none() || owner.is_some())
                {
                    detail.push_str(" · ");
                    detail.push_str(&describe(server, &source));
                }
            }
        }
        self.trace.audit_record(
            player.as_ref(),
            location_at(&world, victim.get_position()),
            Action::Kill,
            detail,
        );
    }
}

pub(super) struct Spawn {
    world: Option<(u64, u64)>,
    player: Option<uuid::Uuid>,
    origin: Option<Location>,
    reason: String,
}

impl Audit {
    fn pending_spawn(&self, id: i32, spawn: Spawn) {
        let mut state = self.lock();
        if state.spawns.len() < QUEUE_LIMIT {
            state.spawns.insert(id, spawn);
        }
    }

    fn spawner(&self, id: i32, at: BlockPos, reason: &str) {
        self.pending_spawn(
            id,
            Spawn {
                world: None,
                player: None,
                origin: None,
                reason: format!("{reason} {},{},{}", at.x, at.y, at.z),
            },
        );
    }

    fn finish_tick(&self, server: &Server) {
        let spawns = {
            let mut state = self.lock();
            state.hits.clear();
            state.blocks.clear();
            state.entities.clear();
            std::mem::take(&mut state.spawns)
        };
        if spawns.is_empty() {
            return;
        }
        // Creature and spawner notifications precede EntitySpawnEvent and can still fail.
        // Retain only confirmed entities. Unrelated natural spawns have no pending entry.
        let worlds = server.get_all_worlds();
        for (id, spawn) in spawns {
            let Some((world, entity)) = worlds
                .iter()
                .filter(|w| spawn.world.is_none_or(|uid| uid == uuid_key(w.get_uuid())))
                .find_map(|w| w.get_entity_by_id(id).map(|e| (w, e)))
            else {
                continue;
            };
            if !entity.is_valid() {
                continue;
            }
            let player = spawn.player.and_then(|uid| server.get_player_by_uuid(uid));
            let loc = spawn
                .origin
                .unwrap_or_else(|| location_at(world, entity.get_position()));
            let detail = format!("{} · {}", describe(server, &entity), spawn.reason);
            self.trace
                .audit_record(player.as_ref(), loc, Action::Spawn, detail);
        }
    }
}

listeners! {
    EntityDamageEvent => |audit, _, e| {
        // Each new hit replaces the previous source, including environmental hits.
        let mut state = audit.lock();
        state.hits.remove(&e.entity_id);
        if !e.cancelled && state.hits.len() < QUEUE_LIMIT {
            state.hits.insert(e.entity_id, Hit {cause: e.damage_type, source: None});
        }
    }
    EntityDamageByEntityEvent => |audit, _, e| {
        if !e.cancelled && let Some(hit) = audit.lock().hits.get_mut(&e.entity_id) {
            hit.source = Some((e.damager_id, e.shooter_uuid));
        }
    }
    EntityDeathEvent => |audit, server, e| {
        audit.death(&server, e.entity_id);
    }
    CreatureSpawnEvent => |audit, _, e| {
        if !e.cancelled && matches!(e.spawn_reason.as_str(), "spawner_egg" | "dispense_egg" | "bucket") {
            audit.pending_spawn(e.entity_id, Spawn {
                world: Some(uuid_key(e.target_world.get_uuid())),
                player: e.player.as_ref().map(Player::get_id),
                origin: Some(location_at(&e.target_world, e.position)),
                reason: e.spawn_reason,
            });
        }
    }
    SpawnerSpawnEvent => |audit, _, e| {
        if !e.cancelled {
            audit.spawner(e.entity_id, e.spawner_pos, "spawner");
        }
    }
    TrialSpawnerSpawnEvent => |audit, _, e| {
        if !e.cancelled {
            audit.spawner(e.entity_id, e.spawner_pos, "trial_spawner");
        }
    }
    ServerTickEndEvent => |audit, server, _e| {
        audit.finish_tick(&server);
    }
}
