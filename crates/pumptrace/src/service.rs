use crate::{
    commands,
    events::{self, Capture},
    presentation,
    rollback::Plan,
    storage::{DatabaseConfig, Journal, MAX_BATCH},
    tracking, windows,
};
use anyhow::{Context, Result, ensure};
use pumptrace_i18n::Catalog;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) page_size: usize,
    pub(crate) max_edits: usize,
    pub(crate) preview_seconds: i64,
    pub(crate) log_chat: bool,
    pub(crate) log_commands: bool,
    pub(crate) log_signs: bool,
    pub(crate) download_translations: bool,
    pub(crate) database: DatabaseConfig,
}

pub(crate) struct Settings {
    pub(crate) config: Config,
    pub(crate) catalog: Catalog,
}

impl Settings {
    pub(crate) fn read(dir: &Path, install: bool) -> Result<Self> {
        const LIMIT: u64 = 128 * 1024;
        let path = dir.join("config.toml");
        if install && !path.try_exists()? {
            fs::create_dir_all(dir)?;
            fs::write(&path, include_str!("../../../config.toml"))?;
        }
        let mut data = String::new();
        fs::File::open(&path)
            .with_context(|| format!("cannot read {}", path.display()))?
            .take(LIMIT + 1)
            .read_to_string(&mut data)?;
        ensure!(data.len() <= LIMIT as usize, "config.toml is too large");
        let config: Config = toml::from_str(&data).map_err(|e| {
            anyhow::anyhow!(
                "invalid config.toml near byte {}",
                e.span().map_or(0, |s| s.start)
            )
        })?;
        ensure!(
            (1..=20).contains(&config.page_size)
                && (1..=MAX_BATCH).contains(&config.max_edits)
                && (10..=300).contains(&config.preview_seconds),
            "invalid config.toml limits"
        );
        let catalog = Catalog::load(dir, install).map_err(anyhow::Error::msg)?;
        Ok(Self { config, catalog })
    }
}

pub(crate) struct Runtime {
    pub(crate) db: Journal,
    pub(crate) capture: Capture,
    pub(crate) pistons: events::piston::Pistons,
    pub(crate) tracker: tracking::Tracker,
    pub(crate) windows: HashMap<String, windows::Window>,
    pub(crate) modes: HashMap<String, windows::Modes>,
    pub(crate) clearing: HashMap<String, commands::clear::Confirmation>,
    pub(crate) repair: Option<commands::recover::Preview>,
    pub(crate) scans: HashMap<String, u32>,
    pub(crate) inspectors: HashSet<String>,
    pub(crate) searches: HashMap<String, commands::Lookup>,
    pub(crate) paused: bool,
    pub(crate) plans: HashMap<String, Plan>,
    pub(crate) transfers: crate::transfer::Group,
    pub(crate) applying: bool,
    pub(crate) replaying_blocks: bool,
}

#[derive(Clone)]
pub(crate) struct Trace(pub(crate) Arc<Service>);
pub(crate) struct Service {
    pub(crate) dir: PathBuf,
    settings: Mutex<Arc<Settings>>,
    reloading: Mutex<()>,
    runtime: Mutex<Runtime>,
    pub(crate) materials: presentation::Materials,
}

impl Trace {
    pub(crate) fn settings(&self) -> Arc<Settings> {
        self.0
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn reload(&self) -> Result<usize> {
        let _writer = self
            .0
            .reloading
            .try_lock()
            .map_err(|_| anyhow::anyhow!("reload already in progress"))?;
        let next = Settings::read(&self.0.dir, false)?;
        let count = next.catalog.pack_count();
        let current = self.settings();
        ensure!(
            current.config.database == next.config.database
                && current.config.download_translations == next.config.download_translations,
            "database and translation download settings require a restart"
        );
        *self
            .0
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(next);
        Ok(count)
    }

    pub(crate) fn open(dir: &Path) -> Result<Self> {
        let settings = Settings::read(dir, true)?;
        let db = Journal::connect(dir, &settings.config.database)?;
        crate::transfer::load_evidence(dir, &db)?;
        let mut tracker = tracking::Tracker::default();
        tracker.held = db.held_players()?;
        tracker.check_login.clone_from(&tracker.held);
        Ok(Self(Arc::new(Service {
            dir: dir.to_path_buf(),
            settings: Mutex::new(Arc::new(settings)),
            reloading: Mutex::new(()),
            materials: presentation::Materials::default(),
            runtime: Mutex::new(Runtime {
                capture: Capture::open(dir, &db)?,
                transfers: crate::transfer::Group::default(),
                db,
                windows: HashMap::new(),
                modes: HashMap::new(),
                clearing: HashMap::new(),
                repair: None,
                scans: HashMap::new(),
                pistons: events::piston::Pistons::default(),
                tracker,
                inspectors: HashSet::new(),
                searches: HashMap::new(),
                paused: false,
                plans: HashMap::new(),
                applying: false,
                replaying_blocks: false,
            }),
        })))
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Runtime> {
        self.0
            .runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
#[test]
fn reload_only_publishes_config_and_language_together() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    // Preseed the journal identity so native tests do not need the Wasm UUID host.
    Journal::open(&path.join("history.sqlite3"))?
        .identity(|| "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into())?;
    let trace = Trace::open(path)?;
    let previous = trace.language(None);
    let config = path.join("config.toml");
    let changed = fs::read_to_string(&config)?.replace("page_size = 6", "page_size = 3");
    fs::write(&config, &changed)?;
    let file = path.join("lang/zh_cn.json");
    fs::write(&file, r#"{"empty":"{unexpected}"}"#)?;
    assert!(trace.reload().is_err());
    assert_eq!(trace.settings().config.page_size, 6);
    fs::write(&file, r#"{"empty":"empty-override"}"#)?;
    fs::write(
        &config,
        changed.replace(
            "download_translations = true",
            "download_translations = false",
        ),
    )?;
    assert!(trace.reload().is_err());
    assert_eq!(
        trace.language(None).text("empty", &[]),
        previous.text("empty", &[])
    );
    fs::write(&config, changed)?;
    {
        let _other = trace
            .0
            .reloading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(trace.reload().is_err());
    }
    assert!(trace.reload()? >= 2);
    assert_eq!(trace.settings().config.page_size, 3);
    assert_eq!(trace.language(None).text("empty", &[]), "empty-override");
    assert_ne!(previous.text("empty", &[]), "empty-override");
    Ok(())
}
