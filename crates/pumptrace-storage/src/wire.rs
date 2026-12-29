//! Adapted from PumpSync (Apache-2.0) for PumpTrace's SQL connections.
use anyhow::{Context, Result, ensure};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, Stream,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use std::{
    io::{self, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};

// Apply one deadline across partial I/O and the multiple reads that rustls
// may need for one record. A peer sending a trickle must not stall a tick.
struct Socket {
    stream: TcpStream,
    deadline: Instant,
}

impl Socket {
    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|time| !time.is_zero())
            .ok_or_else(|| io::ErrorKind::TimedOut.into())
    }
}

impl Read for Socket {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.remaining()?))?;
        self.stream.read(bytes)
    }
}

impl Write for Socket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

pub(super) struct Tls(Arc<ClientConfig>);

impl Tls {
    pub fn new(ca: Option<&[u8]>) -> Result<Self> {
        // A private CA replaces public roots for this database.
        let roots = if let Some(pem) = ca {
            let mut roots = RootCertStore::empty();
            for root in CertificateDer::pem_slice_iter(pem) {
                roots.add(root.context("invalid database CA certificate")?)?;
            }
            ensure!(!roots.is_empty(), "no CA certificates in database PEM file");
            roots
        } else {
            RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned())
        };
        let config = ClientConfig::builder_with_provider(
            rustls::crypto::aws_lc_rs::default_provider().into(),
        )
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self(Arc::new(config)))
    }
}

pub(super) struct Wire {
    tcp: Socket,
    tls: Option<Box<ClientConnection>>,
}

impl Wire {
    pub fn connect(host: &str, port: u16, timeout: Duration) -> Result<Self> {
        let deadline = Instant::now() + timeout;
        let mut failure = None;
        for addr in (host, port).to_socket_addrs()?.take(16) {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .context("database connection timed out")?;
            match TcpStream::connect_timeout(&addr, remaining) {
                Ok(tcp) => {
                    // A refused IPv6 connect can wake WASI's write poll without an error.
                    if let Err(e) = tcp.peer_addr() {
                        failure = Some(e);
                        continue;
                    }
                    #[cfg(not(target_os = "wasi"))]
                    tcp.set_nodelay(true)?;
                    return Ok(Self {
                        tcp: Socket {
                            stream: tcp,
                            deadline,
                        },
                        tls: None,
                    });
                }
                Err(e) => failure = Some(e),
            }
        }
        Err(failure.context("no addresses for database server")?.into())
    }

    pub fn upgrade(&mut self, host: &str, tls: &Tls) -> Result<()> {
        ensure!(self.tls.is_none(), "duplicate TLS upgrade");
        let mut session =
            ClientConnection::new(tls.0.clone(), ServerName::try_from(host.to_owned())?)?;
        session.complete_io(&mut self.tcp)?;
        self.tls = Some(Box::new(session));
        Ok(())
    }

    pub fn set_deadline(&mut self, deadline: Instant) {
        self.tcp.deadline = deadline;
    }
}

impl Read for Wire {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match &mut self.tls {
            Some(tls) => Stream::new(tls.as_mut(), &mut self.tcp).read(bytes),
            None => self.tcp.read(bytes),
        }
    }
}

impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.tls {
            Some(tls) => Stream::new(tls.as_mut(), &mut self.tcp).write(bytes),
            None => self.tcp.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.tls {
            Some(tls) => Stream::new(tls.as_mut(), &mut self.tcp).flush(),
            None => self.tcp.flush(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_custom_ca_is_not_ignored() {
        assert!(Tls::new(Some(b"invalid certificate")).is_err());
    }
}
