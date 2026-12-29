use super::Pg;
use crate::{
    Config,
    wire::{Tls, Wire},
};
use anyhow::{Context, Result, bail, ensure};
use bytes::BytesMut;
use fallible_iterator::FallibleIterator;
use postgres_protocol::{
    authentication::{
        md5_hash,
        sasl::{ChannelBinding, ScramSha256},
    },
    message::{backend::Message, frontend},
};
use std::io::{BufReader, Read, Write};

impl Pg {
    pub fn connect(c: &Config, tls: Option<&Tls>) -> Result<Self> {
        let timeout = c.timeout();
        let mut wire = Wire::connect(&c.host, c.port, timeout)?;
        let mut buf = BytesMut::new();
        if let Some(tls) = tls {
            frontend::ssl_request(&mut buf);
            wire.write_all(&buf)?;
            buf.clear();
            let mut accepted = [0];
            wire.read_exact(&mut accepted)?;
            ensure!(accepted == *b"S", "PostgreSQL refused TLS");
            wire.upgrade(&c.host, tls)?;
        }
        frontend::startup_message(
            [
                ("user", c.username.as_str()),
                ("database", c.database.as_str()),
                ("client_encoding", "UTF8"),
                ("application_name", "PumpTrace"),
            ],
            &mut buf,
        )?;
        let mut pg = Self {
            stream: BufReader::new(wire),
            statements: Default::default(),
            timeout,
        };
        let mut scram = None;
        let mut authenticated = false;
        loop {
            if !buf.is_empty() {
                pg.stream.get_mut().write_all(&buf)?;
                pg.stream.get_mut().flush()?;
                buf.clear();
            }
            let pass = c.password.as_bytes();
            match pg.read()? {
                Message::AuthenticationSasl(s) => {
                    ensure!(
                        s.mechanisms().any(|m| Ok(m == "SCRAM-SHA-256"))?,
                        "SCRAM-SHA-256 not offered"
                    );
                    let auth = ScramSha256::new(pass, ChannelBinding::unsupported());
                    frontend::sasl_initial_response("SCRAM-SHA-256", auth.message(), &mut buf)?;
                    scram = Some(auth);
                }
                Message::AuthenticationSaslContinue(s) => {
                    let auth = scram.as_mut().context("unexpected SCRAM challenge")?;
                    auth.update(s.data())?;
                    frontend::sasl_response(auth.message(), &mut buf)?;
                }
                Message::AuthenticationSaslFinal(s) => {
                    scram
                        .take()
                        .context("missing SCRAM challenge")?
                        .finish(s.data())?;
                }
                Message::AuthenticationMd5Password(m) => {
                    let response = md5_hash(c.username.as_bytes(), pass, m.salt());
                    frontend::password_message(response.as_bytes(), &mut buf)?;
                }
                Message::AuthenticationCleartextPassword if tls.is_some() => {
                    frontend::password_message(pass, &mut buf)?
                }
                Message::AuthenticationOk if scram.is_none() => authenticated = true,
                Message::ParameterStatus(_)
                | Message::BackendKeyData(_)
                | Message::NoticeResponse(_) => {}
                Message::ReadyForQuery(_) if authenticated => return Ok(pg),
                _ => bail!("unsupported PostgreSQL authentication or handshake"),
            }
        }
    }
}
