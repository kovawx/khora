//! Shared by the two node daemons. Never persist prompts, results, URLs or credentials.
use khora_proto::{AckPayload, TurnDonePayload};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io,
    path::PathBuf,
    sync::OnceLock,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Error, handshake::client::Request},
};

static DAEMON: OnceLock<()> = OnceLock::new();
pub fn enable_daemon_state() {
    let _ = DAEMON.set(());
}

fn key(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

#[derive(Debug, Default)]
pub struct Ledger {
    dir: Option<PathBuf>,
    lock: Option<File>,
    seen: HashSet<String>,
    pub pending: BTreeMap<String, TurnDonePayload>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Claim {
    New,
    Duplicate,
    Uncertain,
}

impl Ledger {
    pub fn open(node: &str) -> io::Result<Self> {
        let root = std::env::var_os("KHORA_RECOVERY_DIR").map(PathBuf::from);
        if root.is_none() && DAEMON.get().is_none() {
            return Ok(Self::default());
        }
        let root = root
            .or_else(|| {
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(|p| PathBuf::from(p).join(".khora/recovery"))
            })
            .ok_or(io::ErrorKind::NotFound)?;
        Self::at(root.join(key(node)))
    }
    fn at(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let mut state = Self {
            dir: Some(dir),
            ..Self::default()
        };
        state.acquire()?;
        Ok(state)
    }
    pub fn release(&mut self) {
        self.lock = None;
    }
    pub fn acquire(&mut self) -> io::Result<()> {
        if let Some(dir) = &self.dir {
            let file = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(dir.join("owner"))?;
            file.try_lock()?;
            self.lock = Some(file);
        }
        Ok(())
    }
    pub fn claim(&mut self, id: &str) -> io::Result<Claim> {
        if self.seen.contains(id) {
            return Ok(Claim::Duplicate);
        }
        if let Some(dir) = &self.dir {
            let path = dir.join(key(id));
            match File::create_new(&path) {
                Ok(file) => {
                    file.sync_all()?;
                    #[cfg(unix)]
                    File::open(dir)?.sync_all()?;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    return Ok(if fs::read(&path)? == b"1" {
                        Claim::Duplicate
                    } else {
                        Claim::Uncertain
                    });
                }
                Err(e) => return Err(e),
            }
        }
        self.seen.insert(id.to_owned());
        Ok(Claim::New)
    }
    pub fn acknowledge(
        &mut self,
        refs: &mut BTreeMap<u64, String>,
        seq: Option<u64>,
        node: &str,
        ack: &AckPayload,
    ) -> io::Result<()> {
        if ack.status_code != 0 || ack.node_id.as_deref() != Some(node) {
            return Ok(());
        }
        if let Some(seq) = seq
            && let Some(id) = refs.get(&seq)
            && Some(id) == ack.turn_id.as_ref()
        {
            if let Some(dir) = &self.dir {
                fs::write(dir.join(key(id)), b"1")?;
            }
            self.pending.remove(id);
            if self.dir.is_some() {
                self.seen.remove(id);
            }
            refs.remove(&seq);
        }
        Ok(())
    }
}

/// Additive fields negotiated with newer Hubs. Empty lists stay off the wire.
#[derive(Debug, serde::Serialize)]
pub struct Registration<'a> {
    #[serde(flatten)]
    pub base: khora_proto::RegisterPayload,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub in_flight_turn_ids: Vec<&'a str>,
}

#[derive(Debug, serde::Deserialize)]
pub struct Welcome {
    #[serde(flatten)]
    pub base: khora_proto::WelcomePayload,
    #[serde(default)]
    pub stale_turn_ids: Vec<String>,
}

/// Track timeout of the oldest outstanding receipt independently from socket health.
#[derive(Debug, Default)]
pub struct Link {
    pub receipts: BTreeMap<u64, String>,
    oldest: Option<u64>,
    age: u8,
    heartbeat: Option<u64>,
    missed: u8,
}

impl Link {
    pub fn expired(&mut self) -> bool {
        let head = self.receipts.keys().next().copied();
        if head.is_some() && head == self.oldest {
            self.age = self.age.saturating_add(1)
        } else {
            self.oldest = head;
            self.age = 0;
        }
        if self.heartbeat.is_some() {
            self.missed = self.missed.saturating_add(1);
        }
        self.missed >= 3 || self.age >= 3
    }
    pub fn sent(&mut self, seq: u64) {
        self.heartbeat.get_or_insert(seq);
    }
    pub fn ack(
        &mut self,
        ledger: &mut Ledger,
        seq: Option<u64>,
        node: &str,
        ack: &AckPayload,
    ) -> io::Result<()> {
        if ack.status_code == 0
            && ack.node_id.as_deref() == Some(node)
            && seq == self.heartbeat
            && seq.is_some()
        {
            self.heartbeat = None;
            self.missed = 0;
        }
        ledger.acknowledge(&mut self.receipts, seq, node, ack)
    }
}

/// Keep HTTP on the same route as the authenticated WS for this session.
pub fn http_builder(relay: Option<&str>) -> reqwest::Result<reqwest::ClientBuilder> {
    let builder = reqwest::Client::builder();
    match relay {
        Some(proxy) => Ok(builder.proxy(reqwest::Proxy::all(format!("http://{proxy}"))?)),
        None if std::env::var_os("KHORA_HUB_PROXY").is_some() => Ok(builder.no_proxy()),
        None => Ok(builder),
    }
}

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub const IO_LIMIT: Duration = Duration::from_secs(6);
/// Direct first. Only an explicitly configured CONNECT relay may tunnel to the
/// same authority. Never retry HTTP rejection or forward origin headers to CONNECT.
pub async fn connect(req: Request) -> Result<(Socket, Option<String>), Error> {
    connect_via(req, std::env::var("KHORA_HUB_PROXY").ok()).await
}

async fn connect_via(
    req: Request,
    proxy: Option<String>,
) -> Result<(Socket, Option<String>), Error> {
    let direct = timeout(IO_LIMIT, tokio_tungstenite::connect_async(req.clone()))
        .await
        .unwrap_or_else(|_| Err(Error::Io(io::ErrorKind::TimedOut.into())));
    match direct {
        Ok((ws, _)) => return Ok((ws, None)),
        Err(Error::Io(_)) if proxy.is_some() && req.uri().scheme_str() == Some("ws") => {}
        Err(err) => return Err(err),
    }
    let relay = proxy.as_deref().unwrap_or_default();
    let host = req
        .uri()
        .host()
        .ok_or(io::ErrorKind::InvalidInput)
        .map_err(io::Error::from)?;
    let target = format!("{}:{}", host, req.uri().port_u16().unwrap_or(80));
    let ws = timeout(IO_LIMIT, async {
        let mut socket = TcpStream::connect(relay).await?;
        socket
            .write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes())
            .await?;
        let mut reply = Vec::new();
        while reply.len() < 8192 && !reply.ends_with(b"\r\n\r\n") {
            reply.push(socket.read_u8().await?);
        }
        if !reply.ends_with(b"\r\n\r\n")
            || !(reply.starts_with(b"HTTP/1.1 200 ") || reply.starts_with(b"HTTP/1.0 200 "))
        {
            return Err(Error::Io(io::ErrorKind::ConnectionRefused.into()));
        }
        tokio_tungstenite::client_async(req, MaybeTlsStream::Plain(socket)).await
    })
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    Ok((ws.0, proxy))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lost_receipt_expires_even_with_healthy_heartbeats() {
        let mut link = Link::default();
        link.receipts.insert(3, "done".into());
        for _ in 0..3 {
            assert!(!link.expired());
        }
        assert!(link.expired());
        let mut silent = Link::default();
        silent.sent(4);
        assert!(!silent.expired());
        assert!(!silent.expired());
        assert!(silent.expired());
    }
    #[test]
    fn restart_and_single_owner() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "ledger-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let mut a = Ledger::at(dir.clone())?;
        assert!(Ledger::at(dir.clone()).is_err());
        assert_eq!(a.claim("unknown")?, Claim::New);
        assert_eq!(a.claim("unknown")?, Claim::Duplicate);
        assert_eq!(a.claim("ok")?, Claim::New);
        let mut refs = BTreeMap::from([(7, "ok".into())]);
        let ack = AckPayload {
            node_id: Some("n".into()),
            turn_id: Some("ok".into()),
            status_code: 0,
            space_id: None,
        };
        a.acknowledge(&mut refs, Some(7), "other", &ack)?;
        a.acknowledge(&mut refs, Some(8), "n", &ack)?;
        assert_eq!(refs.len(), 1);
        a.acknowledge(&mut refs, Some(7), "n", &ack)?;
        assert!(refs.is_empty());
        drop(a);
        let mut b = Ledger::at(dir.clone())?;
        assert_eq!(b.claim("unknown")?, Claim::Uncertain);
        assert_eq!(b.claim("ok")?, Claim::Duplicate);
        drop(b);
        fs::remove_dir_all(dir)
    }
}
