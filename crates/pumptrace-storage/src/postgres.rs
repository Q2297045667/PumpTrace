//! Adapted from PumpSync (Apache-2.0) with extended queries and text results.
use crate::{
    MAX_COLUMNS, MAX_PACKET, Reply, Value,
    statement::{Prepared, Statement},
    wire::Wire,
};
use anyhow::{Context, Result, bail, ensure};
use bytes::BytesMut;
use fallible_iterator::FallibleIterator;
use postgres_protocol::{
    IsNull,
    message::{backend::Message, frontend},
};
use std::{
    fmt::Write as _,
    io::{BufReader, Read, Write},
    time::{Duration, Instant},
};

mod connect;

pub(super) struct Pg {
    stream: BufReader<Wire>,
    statements: Prepared,
    timeout: Duration,
}

impl Pg {
    fn read(&mut self) -> Result<Message> {
        let mut head = [0; 5];
        self.stream.read_exact(&mut head)?;
        let len = u32::from_be_bytes(head[1..].try_into()?) as usize;
        ensure!(
            (4..=MAX_PACKET).contains(&len),
            "invalid PostgreSQL frame length"
        );
        let mut buf = BytesMut::with_capacity(len + 1);
        buf.extend_from_slice(&head);
        buf.resize(len + 1, 0);
        self.stream.read_exact(&mut buf[5..])?;
        let msg = Message::parse(&mut buf)?.context("incomplete PostgreSQL frame")?;
        if let Message::ErrorResponse(error) = msg {
            let mut fields = error.fields();
            let code = fields
                .find(|f| Ok(f.type_() == b'C'))?
                .map(|f| String::from_utf8_lossy(f.value_bytes()).into_owned())
                .unwrap_or_default();
            bail!("PostgreSQL error {code}");
        }
        Ok(msg)
    }

    fn prepare(&mut self, sql: &str, buf: &mut BytesMut) -> Result<String> {
        // Name small reads only. Bulk writes change shape with the batch size
        // and should not evict the hot history and slot queries.
        const MAX_CACHED_SQL: usize = 4096;
        if !sql.starts_with("SELECT ") || sql.len() > MAX_CACHED_SQL {
            frontend::parse("", sql, [], buf)?;
            return Ok(String::new());
        }
        if let Some(id) = self.statements.get(sql) {
            return Ok(id.to_string());
        }
        let evicted = self.statements.evict();
        let id = evicted.unwrap_or(self.statements.len() as u32);
        let name = id.to_string();
        if evicted.is_some() {
            frontend::close(b'S', &name, buf)?;
        }
        frontend::parse(&name, sql, [], buf)?;
        self.statements.insert(sql, id);
        Ok(name)
    }

    pub fn run(&mut self, statement: &Statement<'_>) -> Result<Reply> {
        self.stream
            .get_mut()
            .set_deadline(Instant::now() + self.timeout);
        let mut buf = BytesMut::new();
        if statement.params.is_empty() {
            frontend::query(&statement.sql, &mut buf)?;
        } else {
            // Close/Parse on a miss shares one round trip with Bind and Execute.
            // Any protocol error discards the session and its statement names.
            let name = self.prepare(&statement.sql, &mut buf)?;
            frontend::bind(
                "",
                &name,
                [],
                &statement.params,
                |param, out| {
                    match param {
                        Value::Null => return Ok(IsNull::Yes),
                        Value::Text(s) => out.extend_from_slice(s.as_bytes()),
                        Value::Int(n) => write!(out, "{n}")?,
                    }
                    Ok(IsNull::No)
                },
                [],
                &mut buf,
            )
            .map_err(|_| anyhow::anyhow!("failed to bind PostgreSQL parameters"))?;
            frontend::execute("", 0, &mut buf)?;
            frontend::sync(&mut buf);
        }
        self.stream.get_mut().write_all(&buf)?;
        self.stream.get_mut().flush()?;
        let mut reply = Reply::default();
        loop {
            match self.read()? {
                Message::DataRow(r) => {
                    let mut ranges = r.ranges();
                    let width = ranges.size_hint().0;
                    ensure!(width <= MAX_COLUMNS, "too many PostgreSQL columns");
                    let mut row = Vec::with_capacity(width);
                    while let Some(range) = ranges.next()? {
                        row.push(match range {
                            None => None,
                            Some(range) => Some(str::from_utf8(&r.buffer()[range])?.to_owned()),
                        });
                    }
                    reply.push(row)?;
                }
                Message::CommandComplete(command) => {
                    let tag = command.tag()?;
                    if let Some((_, count)) = tag.rsplit_once(' ')
                        && let Ok(count) = count.parse::<u64>()
                    {
                        reply.affected = count;
                    }
                }
                Message::CloseComplete
                | Message::ParseComplete
                | Message::BindComplete
                | Message::RowDescription(_)
                | Message::ParameterStatus(_)
                | Message::NoticeResponse(_) => {}
                Message::ReadyForQuery(_) => return Ok(reply),
                _ => bail!("unexpected PostgreSQL response"),
            }
        }
    }
}
