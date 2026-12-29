//! PumpTrace, a Pumpkin WIT component for block and inventory history.
mod block_entity;
mod commands;
mod events;
mod filter;
mod ground;
mod items;
mod offline;
mod presentation;
mod rollback;
mod service;
mod storage;
mod tracking;
mod transfer;
mod windows;

use pumpkin_plugin_api::{
    Context, Player, Plugin, PluginMetadata, Server, World,
    host::logging::{self, Level},
    permissions, uuid,
};
use service::{Runtime, Trace};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const NAME: &str = "PumpTrace";
const VERSION: &str = match option_env!("PUMPKIN_PLUGIN_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

// Market distributes just the component. Keep the storage driver's notices with it.
#[cfg(target_family = "wasm")]
#[used]
#[unsafe(link_section = "pumptrace.storage.NOTICE")]
static STORAGE_NOTICE: [u8; include_bytes!("../../pumptrace-storage/NOTICE").len()] =
    *include_bytes!("../../pumptrace-storage/NOTICE");

#[cfg(target_family = "wasm")]
#[used]
#[unsafe(link_section = "pumptrace.storage.LICENSE")]
static STORAGE_LICENSE: [u8; include_bytes!("../../pumptrace-storage/LICENSE").len()] =
    *include_bytes!("../../pumptrace-storage/LICENSE");

fn warn(error: impl std::fmt::Display) {
    logging::log(Level::Warn, &format!("{NAME}: {error}"));
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn new_uuid() -> String {
    uuid::to_string(uuid::generate())
}

fn player_id(player: &Player) -> String {
    uuid::to_string(player.get_id())
}

// Runtime UUIDs change across restarts and multiple dimensions can share a folder.
fn world_key(world: &World) -> String {
    format!(
        "{}@{}#{}",
        world.get_name(),
        world.get_dimension(),
        world.get_seed()
    )
}

// Custom folders can share a basename. Never choose between indistinguishable worlds.
fn unique_worlds(server: &Server) -> HashMap<String, World> {
    let mut worlds = HashMap::new();
    let mut ambiguous = HashSet::new();
    for world in server.get_all_worlds() {
        let key = world_key(&world);
        if worlds.insert(key.clone(), world).is_some() {
            ambiguous.insert(key);
        }
    }
    for key in ambiguous {
        worlds.remove(&key);
    }
    worlds
}

fn world_label(key: &str) -> &str {
    key.rsplit_once('#').map_or(key, |(label, _)| label)
}

struct PumpTrace(Mutex<Option<Trace>>);

impl Plugin for PumpTrace {
    fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            name: NAME.into(),
            version: VERSION.into(),
            authors: vec!["PumpTrace contributors".into()],
            description: env!("CARGO_PKG_DESCRIPTION").into(),
            dependencies: vec![],
            permissions: vec![
                permissions::FS_READ_DATA.into(),
                permissions::FS_WRITE_DATA.into(),
                permissions::HTTP_OUTBOUND.into(),
                permissions::NETWORK_DNS.into(),
                permissions::NETWORK_TCP_CONNECT.into(),
                permissions::NETWORK_UDP_BIND.into(),
            ],
        }
    }

    async fn on_load(&self, ctx: Context) -> pumpkin_plugin_api::Result<()> {
        let trace =
            Trace::open(Path::new(&ctx.get_data_folder())).map_err(|e| format!("{NAME}: {e:#}"))?;
        trace.load_materials(&ctx.get_server()).await;
        windows::register(&trace, &ctx);
        trace.register_commands(&ctx).await?;
        trace.register_events(&ctx);
        trace.register_environment(&ctx);
        trace.register_pistons(&ctx);
        trace.register_tracking(&ctx);
        trace.register_audit(&ctx);
        let backend = trace.settings().config.database.label();
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(trace);
        logging::log(Level::Info, &format!("PumpTrace: {backend} history ready"));
        Ok(())
    }

    async fn on_unload(&self, ctx: Context) -> pumpkin_plugin_api::Result<()> {
        let trace = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(trace) = trace {
            let server = ctx.get_server();
            trace.close_windows(&server).await;
            trace.sample_items(&server, None).await;
            for player in server.get_all_players() {
                trace.remember(&player).await;
            }
            trace.shutdown(&server).await;
        }
        Ok(())
    }
}

pumpkin_plugin_api::register_plugin!(PumpTrace);
