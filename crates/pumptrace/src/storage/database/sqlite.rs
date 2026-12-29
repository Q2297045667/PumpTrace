use super::{Database, Row};
use anyhow::{Context, Result, bail, ensure};
use pumptrace_storage::{MAX_PACKET, MAX_ROWS, Value};
use rusqlite::{OpenFlags, params_from_iter, types::ValueRef};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, UdpSocket},
    ops::Deref,
    path::Path,
};

pub(crate) struct Local {
    // Drop the connection before releasing exclusive ownership.
    connection: rusqlite::Connection,
    _owner: Option<UdpSocket>,
}

impl Deref for Local {
    type Target = rusqlite::Connection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

const OWNER_PREFIX: &str = "PumpTrace ";
const MIN_PORT: u16 = 1024;
const PORT_DIGITS: usize = 5;

fn bind_owner(port: u16) -> Result<UdpSocket> {
    UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).with_context(|| {
        format!("cannot acquire SQLite ownership on 127.0.0.1:{port} (network.udp.bind)")
    })
}

// A bound loopback socket dies with the process, even on SIGKILL. All
// users of this directory must share one network namespace.
fn acquire_owner(path: &Path) -> Result<UdpSocket> {
    ensure!(
        !path.with_added_extension("lock").try_exists()?,
        "SQLite .lock already exists, verify exclusive access offline"
    );
    let owner = path.with_added_extension("owner");
    match File::open(&owner) {
        Ok(file) => {
            let mut value = String::new();
            file.take((OWNER_PREFIX.len() + PORT_DIGITS + 1) as u64)
                .read_to_string(&mut value)?;
            let port = value
                .strip_prefix(OWNER_PREFIX)
                .filter(|s| s.len() == PORT_DIGITS && s.bytes().all(|c| c.is_ascii_digit()))
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|&p| p >= MIN_PORT)
                .context("invalid SQLite .owner file")?;
            // Never try a different port on contention, including when a copy
            // of the database is still live elsewhere on this machine.
            bind_owner(port)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let socket = bind_owner(0)?;
            let port = socket.local_addr()?.port();
            ensure!(port >= MIN_PORT, "invalid SQLite ownership port");
            // Only one concurrent initializer can publish a port. Do not open
            // the database until readers can find the same bound socket.
            let tmp = owner.with_added_extension(format!("{port}.tmp"));
            let mut file = File::create_new(&tmp)?;
            let published = (|| {
                write!(file, "{OWNER_PREFIX}{port:0PORT_DIGITS$}")?;
                file.sync_all()?;
                drop(file);
                fs::hard_link(&tmp, owner)
            })();
            let _ = fs::remove_file(tmp);
            published.context("cannot publish SQLite .owner")?;
            Ok(socket)
        }
        Err(error) => Err(error.into()),
    }
}

fn parameter(value: &Value) -> ValueRef<'_> {
    match value {
        Value::Null => ValueRef::Null,
        Value::Int(i) => ValueRef::Integer(*i),
        Value::Text(s) => ValueRef::Text(s.as_bytes()),
    }
}

// SQLite rewrites full index pages through WASI. Rowid already supplies the
// edit ID, and most rows have no review, rollback, or session metadata.
pub(super) fn index<'a>(name: &str, columns: &'a str) -> &'a str {
    match name {
        "session_names" => "edits(uuid,id) WHERE action='session'",
        "review" => "edits(id) WHERE unconfirmed=1",
        "batch_history" => "edits(rolled_by) WHERE rolled_by IS NOT NULL",
        "uuid_history" => "edits(lower(uuid),id)",
        // Keep pages in ID order while covering global player/action counts.
        "player_history" => "edits(lower(player),id,action) WHERE unconfirmed=0",
        _ => columns,
    }
}

impl Database {
    pub(in crate::storage) fn local(path: &Path) -> Result<Self> {
        // WASI lacks POSIX file locks. Only use a lockless VFS with our
        // exclusive owner held throughout hot-journal recovery and close.
        let owner = if cfg!(test) && path == Path::new(":memory:") {
            None
        } else {
            Some(acquire_owner(path)?)
        };
        let db = rusqlite::Connection::open_with_flags_and_vfs(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            "unix-none",
        )?;
        db.busy_timeout(std::time::Duration::ZERO)?;
        // A write wave touches separate player, UUID and resource index pages.
        // Keep those leaves across batches without changing journal durability.
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY; PRAGMA cache_size=-16384;",
        )?;
        db.set_prepared_statement_cache_capacity(32);
        Ok(Self::Local(Local {
            connection: db,
            _owner: owner,
        }))
    }
}

pub(super) fn execute(db: &rusqlite::Connection, sql: &str, args: &[Value]) -> Result<usize> {
    Ok(db
        .prepare_cached(sql)?
        .execute(params_from_iter(args.iter().map(parameter)))?)
}

pub(super) fn query(db: &rusqlite::Connection, sql: &str, args: &[Value]) -> Result<Vec<Row>> {
    let mut stmt = db.prepare_cached(sql)?;
    let width = stmt.column_count();
    let mut rows = stmt.query(params_from_iter(args.iter().map(parameter)))?;
    let mut result = Vec::new();
    let mut bytes = 0;
    while let Some(r) = rows.next()? {
        bytes += width * size_of::<Option<String>>();
        let mut cells = Vec::with_capacity(width);
        for i in 0..width {
            cells.push(match r.get_ref(i)? {
                ValueRef::Integer(v) => Some(v.to_string()),
                ValueRef::Text(s) => {
                    bytes += s.len();
                    ensure!(bytes <= MAX_PACKET, "query result exceeds 16 MiB");
                    Some(std::str::from_utf8(s)?.to_owned())
                }
                ValueRef::Null => None,
                _ => bail!("unexpected SQLite cell"),
            });
        }
        ensure!(
            result.len() < MAX_ROWS && bytes <= MAX_PACKET,
            "query result too large"
        );
        result.push(Row(cells));
    }

    Ok(result)
}

#[test]
fn exclusive_owner_survives_idle_periods_and_reopens_without_removing_foreign_locks() -> Result<()>
{
    use crate::storage::Journal;

    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("owner-test-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("history.sqlite3");
    let lock = path.with_added_extension("lock");
    let first = Journal::open(&path)?;
    assert!(!lock.exists());
    assert!(Journal::open(&path).is_err());
    drop(first);
    let reopened = Journal::open(&path)?;
    assert_eq!(reopened.stats()?, (0, 0, 0, 0));
    drop(reopened);

    fs::create_dir(&lock)?;
    assert!(Journal::open(&path).is_err());
    assert!(lock.is_dir());
    fs::remove_dir(lock)?;
    fs::write(path.with_added_extension("owner"), "PumpTrace 0")?;
    assert!(Journal::open(&path).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}
