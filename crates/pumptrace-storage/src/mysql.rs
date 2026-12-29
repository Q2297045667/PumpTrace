//! Adapted from PumpSync (Apache-2.0) with binary binds and a bounded statement cache.
use crate::{
    Config, MAX_PACKET, MAX_PARAMETERS, Reply, Value,
    statement::{Prepared, Statement},
    wire::{Tls, Wire},
};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};
use turnloop_mysql::{Connection, Value as Param};

mod protocol;

// Only one command is ever outstanding on a session.
const QUERY: u64 = 1;

pub(super) struct MySql {
    wire: Wire,
    protocol: Connection,
    timeout: Duration,
    statements: Prepared,
}

impl MySql {
    pub fn connect(c: &Config, tls: Option<&Tls>) -> Result<Self> {
        let timeout = c.timeout();
        let protocol = Connection::new(turnloop_mysql::Config {
            user: c.username.clone(),
            password: c.password.as_bytes().to_vec(),
            database: Some(c.database.clone()),
            tls: tls.is_some(),
            max_buffer: MAX_PACKET,
            // turnloop shares this limit between column and parameter metadata.
            max_columns: MAX_PARAMETERS,
            connect_deadline: Some(Instant::now() + timeout),
            ..Default::default()
        })?;
        let wire = Wire::connect(&c.host, c.port, timeout)?;
        let mut db = Self {
            wire,
            protocol,
            timeout,
            statements: Prepared::default(),
        };
        db.drive(tls.map(|cfg| (c.host.as_str(), cfg)))?;
        // Queue claims must be durable before the caller touches the world.
        // Truncating a snapshot would make a later restore unsafe.
        db.run(&Statement::plain(
            "SET NAMES utf8mb4, SESSION autocommit=1, SESSION sql_mode=CONCAT_WS(',',NULLIF(@@SESSION.sql_mode,''),'STRICT_ALL_TABLES')",
        ))?;
        Ok(db)
    }

    pub fn run(&mut self, statement: &Statement<'_>) -> Result<Reply> {
        let deadline = Instant::now() + self.timeout;
        self.wire.set_deadline(deadline);
        if statement.params.is_empty() {
            self.protocol.query(QUERY, &statement.sql, Some(deadline))?;
        } else {
            let id = self.prepare(&statement.sql, deadline)?;
            let params: Vec<_> = statement
                .params
                .iter()
                .map(|v| match v {
                    Value::Text(s) => Param::Bytes(s.as_bytes().to_vec()),
                    Value::Int(i) => Param::Int(*i),
                    Value::Null => Param::NULL,
                })
                .collect();
            self.protocol.execute(QUERY, id, &params, Some(deadline))?;
        }
        self.drive(None)
    }

    fn prepare(&mut self, sql: &str, deadline: Instant) -> Result<u32> {
        if let Some(id) = self.statements.get(sql) {
            return Ok(id);
        }
        let close = if let Some(id) = self.statements.evict() {
            // COM_STMT_CLOSE has no reply. Buffer it with PREPARE to avoid a
            // delayed ACK per eviction on WASI, where TCP_NODELAY is unavailable.
            // An error before flush discards the entire physical connection.
            self.protocol.close_statement(QUERY, id)?;
            let packet = self.protocol.output().to_vec();
            ensure!(
                self.protocol.consume_output(packet.len())?,
                "missing MySQL statement close completion"
            );
            self.drive(None)?;
            Some(packet)
        } else {
            None
        };
        self.protocol.prepare(QUERY, sql, Some(deadline))?;
        if close.is_some() {
            self.send(close)?;
        }
        self.drive(None)?;
        let id = self
            .protocol
            .statements()
            .last()
            .context("missing MySQL statement id")?
            .id;
        self.statements.insert(sql, id);
        Ok(id)
    }
}
