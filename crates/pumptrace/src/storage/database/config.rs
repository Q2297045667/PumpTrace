use super::{Database, remote};
use anyhow::{Result, ensure};
use pumptrace_storage::{Config, Connection, Kind};
use serde::Deserialize;
use std::{cell::RefCell, fs, path::Path};

#[derive(Deserialize, PartialEq, Eq)]
#[serde(tag = "backend", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum DatabaseConfig {
    Sqlite {},
    Mysql(Remote),
    Postgresql(Remote),
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Remote {
    host: String,
    port: Option<u16>,
    database: String,
    username: String,
    password: String,
    tls: Option<bool>,
    ca_file: Option<String>,
    timeout_ms: Option<u64>,
}

impl DatabaseConfig {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Sqlite {} => "SQLite",
            Self::Mysql(_) => "MySQL",
            Self::Postgresql(_) => "PostgreSQL",
        }
    }

    pub(in crate::storage) fn connect(&self, dir: &Path) -> Result<Database> {
        let (remote, kind, port) = match self {
            Self::Sqlite {} => return Database::local(&dir.join("history.sqlite3")),
            Self::Mysql(r) => (r, Kind::MySql, remote::MYSQL_PORT),
            Self::Postgresql(r) => (r, Kind::Postgres, remote::POSTGRES_PORT),
        };
        let timeout_ms = remote.timeout_ms.unwrap_or(3000);
        let port = remote.port.unwrap_or(port);
        ensure!(
            port > 0 && (100..=60_000).contains(&timeout_ms),
            "invalid database port or timeout"
        );
        ensure!(
            [&remote.host, &remote.database, &remote.username]
                .into_iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 255 && !s.contains('\0'))
                && !remote.password.contains('\0'),
            "invalid database connection fields"
        );
        let ca_pem = if let Some(name) = &remote.ca_file {
            ensure!(
                Path::new(name).file_name() == Some(name.as_ref()),
                "invalid ca_file"
            );
            let path = dir.join(name);
            ensure!(
                fs::metadata(&path)?.len() <= 1024 * 1024,
                "database certificate too large"
            );
            Some(fs::read(path)?)
        } else {
            None
        };
        let conn = Connection::open(Config {
            kind,
            host: remote.host.clone(),
            port,
            database: remote.database.clone(),
            username: remote.username.clone(),
            password: remote.password.clone(),
            tls: remote.tls.unwrap_or(true),
            ca_pem,
            timeout_ms,
        })?;
        Ok(Database::Remote(RefCell::new(Box::new(conn)), kind))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn database_config_rejects_unknown_engines_and_incomplete_connections() -> Result<()> {
        let default = include_str!("../../../../../config.toml");
        let cfg: crate::service::Config = toml::from_str(default)?;
        assert!(matches!(cfg.database, DatabaseConfig::Sqlite {}));
        for backend in ["mysql", "postgresql", "mariadb", "postgres", "other"] {
            assert!(
                toml::from_str::<crate::service::Config>(
                    &default.replace("\"sqlite\"", &format!("\"{backend}\""))
                )
                .is_err()
            );
        }
        assert!(
            toml::from_str::<crate::service::Config>(&format!("{default}\nusername='wrong'"))
                .is_err()
        );
        Ok(())
    }
}
