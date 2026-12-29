use crate::{
    Config, Kind, Reply, Row, Value, mysql::MySql, postgres::Pg, statement::Statement, wire::Tls,
};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};

const IDLE_PROBE: Duration = Duration::from_secs(30);

enum Session {
    MySql(Box<MySql>),
    Postgres(Pg),
}

impl Session {
    fn connect(config: &Config, tls: Option<&Tls>) -> Result<Self> {
        match config.kind {
            Kind::MySql => Ok(Self::MySql(Box::new(MySql::connect(config, tls)?))),
            Kind::Postgres => Ok(Self::Postgres(Pg::connect(config, tls)?)),
        }
    }

    fn run(&mut self, statement: &Statement<'_>) -> Result<Reply> {
        match self {
            Self::MySql(mysql) => mysql.run(statement),
            Self::Postgres(pg) => pg.run(statement),
        }
    }
}

/// A transaction stays on its original socket, even if a command fails.
pub struct Connection {
    config: Config,
    tls: Option<Tls>,
    session: Option<Session>,
    transaction: bool,
    last_used: Instant,
}

impl Connection {
    pub fn open(config: Config) -> Result<Self> {
        ensure!(
            config.tls || config.ca_pem.is_none(),
            "database CA requires TLS"
        );
        let tls = config
            .tls
            .then(|| Tls::new(config.ca_pem.as_deref()))
            .transpose()?;
        let session = Session::connect(&config, tls.as_ref())?;
        Ok(Self {
            config,
            tls,
            session: Some(session),
            transaction: false,
            last_used: Instant::now(),
        })
    }

    pub fn begin(&mut self) -> Result<()> {
        ensure!(!self.transaction, "nested database transaction");
        self.execute("BEGIN", &[])?;
        self.transaction = true;
        Ok(())
    }

    pub fn commit(&mut self) -> Result<()> {
        ensure!(self.transaction, "no active transaction");
        let result = self.execute("COMMIT", &[]);
        self.transaction = false;
        result.map(|_| ())
    }

    pub fn rollback(&mut self) -> Result<()> {
        // Closing a broken session already discards the server's transaction.
        let result = if self.transaction && self.session.is_some() {
            self.execute("ROLLBACK", &[]).map(|_| ())
        } else {
            Ok(())
        };
        self.transaction = false;
        result
    }

    pub fn execute(&mut self, sql: &str, values: &[Value]) -> Result<u64> {
        Ok(self.run(sql, values)?.affected)
    }

    pub fn query(&mut self, sql: &str, values: &[Value]) -> Result<Vec<Row>> {
        Ok(self.run(sql, values)?.rows)
    }

    fn run(&mut self, sql: &str, values: &[Value]) -> Result<Reply> {
        let statement = Statement::bind(self.config.kind, sql, values)?;
        if !self.transaction {
            // Only the read-only probe can be retried. The actual command may
            // have reached the server even when its response never arrives.
            if self.last_used.elapsed() >= IDLE_PROBE
                && let Some(session) = &mut self.session
                && session.run(&Statement::plain("SELECT 1")).is_err()
            {
                self.session = None;
            }
            if self.session.is_none() {
                self.session = Some(Session::connect(&self.config, self.tls.as_ref())?);
            }
        }
        let session = self.session.as_mut().context("database transaction lost")?;
        let result = session.run(&statement);
        if result.is_err() {
            self.session = None;
        }
        self.last_used = Instant::now();
        result
    }
}
