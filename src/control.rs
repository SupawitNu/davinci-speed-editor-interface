use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

const IO_TIMEOUT: Duration = Duration::from_millis(300);
const IDLE_RECONNECT: Duration = Duration::from_secs(90);
const MAX_REPLY_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) struct Control {
    app: &'static str,
    address: SocketAddr,
    token: Option<String>,
    timeout: Duration,
    connection: Option<Connection>,
    next_id: u64,
}

struct Connection {
    wire: BufReader<TcpStream>,
    last_reply: Instant,
}

#[derive(Deserialize)]
struct Reply {
    id: u64,
    ok: bool,
    error: Option<String>,
    #[serde(default)]
    result: Value,
}

impl Control {
    pub(crate) fn new(app: &'static str, port: u16, token: Option<String>) -> Self {
        Self {
            app,
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            token,
            timeout: IO_TIMEOUT,
            connection: None,
            next_id: 0,
        }
    }

    #[cfg(windows)]
    pub(crate) fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub(crate) fn engine(&mut self, command: &str, params: Value) -> Result<Value> {
        self.request(
            "engine.execute",
            json!({ "command": command, "params": params }),
        )
    }

    pub(crate) fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let mut connection = match self.connection.take() {
            Some(active) if active.last_reply.elapsed() < IDLE_RECONNECT => active,
            _ => Connection::open(self.address, self.timeout)
                .with_context(|| format!("connect to {} at {}", self.app, self.address))?,
        };
        self.next_id += 1;
        let mut request = json!({"id": self.next_id, "method": method, "params": params});
        if let Some(token) = &self.token {
            request["token"] = json!(token);
        }
        // A failed exchange may already have applied the action on the server.
        // Drop the wire and let the next request connect without replaying it.
        let reply = connection
            .exchange(&request, self.next_id)
            .with_context(|| format!("{} control channel", self.app))?;
        if !reply.ok {
            bail!(
                "{} rejected the command: {}",
                self.app,
                reply.error.as_deref().unwrap_or("unknown error")
            );
        }
        self.connection = Some(connection);
        Ok(reply.result)
    }
}

impl Connection {
    fn open(address: SocketAddr, timeout: Duration) -> Result<Self> {
        let stream = TcpStream::connect_timeout(&address, timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        stream.set_nodelay(true)?;
        Ok(Self {
            wire: BufReader::new(stream),
            last_reply: Instant::now(),
        })
    }

    fn exchange(&mut self, request: &Value, id: u64) -> Result<Reply> {
        let mut data = serde_json::to_vec(request)?;
        data.push(b'\n');
        self.wire
            .get_mut()
            .write_all(&data)
            .context("send request")?;
        let mut response = Vec::new();
        (&mut self.wire)
            .take(MAX_REPLY_BYTES)
            .read_until(b'\n', &mut response)
            .context("read reply")?;
        ensure!(
            response.ends_with(b"\n"),
            "connection closed or reply exceeded size limit"
        );
        let reply: Reply = serde_json::from_slice(&response).context("decode reply")?;
        ensure!(reply.id == id, "reply has an unexpected request ID");
        self.last_reply = Instant::now();
        Ok(reply)
    }
}
