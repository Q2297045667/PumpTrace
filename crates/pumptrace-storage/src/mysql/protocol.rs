use super::MySql;
use crate::{MAX_COLUMNS, Reply, wire::Tls};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{Read, Write},
    time::Instant,
};
use turnloop_mysql::{Event, Outcome, RawValue, Value as Param};

impl MySql {
    pub(super) fn send(&mut self, mut prefix: Option<Vec<u8>>) -> Result<()> {
        let bytes = self.protocol.output();
        let length = bytes.len();
        let payload = if let Some(packet) = &mut prefix {
            packet.extend_from_slice(bytes);
            packet.as_slice()
        } else {
            bytes
        };
        self.wire.write_all(payload)?;
        self.wire.flush()?;
        self.protocol.consume_output(length)?;
        Ok(())
    }

    pub(super) fn drive(&mut self, tls_host: Option<(&str, &Tls)>) -> Result<Reply> {
        let mut input = [0; 8192];
        let mut reply = Reply::default();
        loop {
            self.protocol.handle_timeout(Instant::now());
            match self.protocol.next_event()? {
                None => {
                    if !self.protocol.output().is_empty() {
                        self.send(None)?;
                        continue;
                    }
                    let count = self.wire.read(&mut input)?;
                    ensure!(count > 0, "MySQL closed the connection");
                    self.protocol.receive(&input[..count])?;
                }
                Some(Event::UpgradeTls) => {
                    let (host, tls) = tls_host.context("unexpected MySQL TLS upgrade")?;
                    self.send(None)?;
                    self.wire.upgrade(host, tls)?;
                    self.protocol.tls_established()?;
                }
                Some(Event::RsaSeedNeeded) => {
                    let mut seed = [0; 20];
                    getrandom::fill(&mut seed)?;
                    self.protocol.rsa_seed(seed)?;
                }
                Some(Event::Connected { .. }) => return Ok(reply),
                Some(Event::Row { row, .. }) => {
                    ensure!(row.len() <= MAX_COLUMNS, "too many MySQL columns");
                    let mut values = Vec::with_capacity(row.len());
                    for cell in row {
                        values.push(match cell? {
                            RawValue::Null | RawValue::Scalar(Param::NULL) => None,
                            RawValue::Bytes(bytes) => Some(str::from_utf8(bytes)?.to_owned()),
                            RawValue::Scalar(Param::Int(i)) => Some(i.to_string()),
                            RawValue::Scalar(Param::UInt(i)) => Some(i.to_string()),
                            RawValue::Scalar(Param::Float(v)) => Some(v.to_string()),
                            RawValue::Scalar(Param::Double(v)) => Some(v.to_string()),
                            _ => bail!("unsupported MySQL result type"),
                        });
                    }
                    reply.push(values)?;
                }
                Some(Event::Ok { packet, .. }) => reply.affected = packet.affected_rows(),
                Some(Event::Error { error, .. }) => {
                    // The server's diagnostic text can contain private player data.
                    bail!(
                        "MySQL error {} ({}, {})",
                        error.errno,
                        error.sql_state,
                        error.code().unwrap_or("unknown")
                    );
                }
                Some(Event::Completed { outcome, .. }) => match outcome {
                    Outcome::Success => return Ok(reply),
                    Outcome::ServerError => bail!("MySQL query failed"),
                    Outcome::Aborted(e) => return Err(e.into()),
                },
                Some(Event::Closed { reason }) => return Err(reason.into()),
                Some(Event::LocalInfile { .. }) => bail!("MySQL local infile is disabled"),
                Some(
                    Event::Progress
                    | Event::AuthFastSuccess
                    | Event::AuthFull
                    | Event::Prepared { .. }
                    | Event::ColumnCount { .. }
                    | Event::Column { .. }
                    | Event::Eof { .. },
                ) => {}
            }
        }
    }
}
