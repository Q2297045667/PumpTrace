//! Persistent SQL sessions for Pumpkin's WASI runtime.

mod connection;
mod mysql;
mod postgres;
mod statement;
mod wire;

use anyhow::{Result, ensure};
pub use connection::Connection;
use std::time::Duration;

pub const MAX_PACKET: usize = 16 * 1024 * 1024;
pub const MAX_ROWS: usize = 65_536;
const MAX_PARAMETERS: usize = 16_384;
const MAX_COLUMNS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    MySql,
    Postgres,
}

pub struct Config {
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    pub password: String,
    pub tls: bool,
    pub ca_pem: Option<Vec<u8>>,
    pub timeout_ms: u64,
}

impl Config {
    fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms.clamp(100, 60_000))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Text(String),
    Null,
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<i64> for Value {
    fn from(number: i64) -> Self {
        Self::Int(number)
    }
}

impl From<i32> for Value {
    fn from(number: i32) -> Self {
        Self::Int(number.into())
    }
}

impl Value {
    /// Conservative wire-size estimate shared by bulk inserts and parameter binding.
    pub fn estimated_bytes(&self) -> usize {
        match self {
            Self::Text(s) => s.len() + 16,
            Self::Int(_) | Self::Null => 32,
        }
    }
}

type Row = Vec<Option<String>>;

#[derive(Default)]
struct Reply {
    affected: u64,
    rows: Vec<Row>,
    bytes: usize,
}

impl Reply {
    fn push(&mut self, row: Row) -> Result<()> {
        self.bytes += size_of::<Row>()
            + row.capacity() * size_of::<Option<String>>()
            + row.iter().flatten().map(String::capacity).sum::<usize>();
        ensure!(
            self.rows.len() < MAX_ROWS && self.bytes <= MAX_PACKET,
            "database result exceeds size limit"
        );
        self.rows.push(row);
        Ok(())
    }
}
