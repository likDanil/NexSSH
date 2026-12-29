//! One optional listener on the existing runtime. A dropped JoinSet cancels its connections.
use super::{Call, Command, Reply, LIMIT};
use crate::Message;
use anyhow::{Context, Result, ensure};
use async_channel::Sender;
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, Response, body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::Deserialize;
use std::{convert::Infallible, fs, io::BufReader, net::SocketAddr, path::Path, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::oneshot, task::JoinSet, time::timeout};
use tokio_rustls::{TlsAcceptor, rustls::ServerConfig};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lan {
    bind: SocketAddr,
    origin: String,
}

impl Lan {
    fn validate(&self) -> Result<()> {
        let url = url::Url::parse(&self.origin)?;
        ensure!(url.scheme() == "https" && url.origin().ascii_serialization() == self.origin
            && url.port_or_known_default() == Some(self.bind.port()) && self.bind.port() != 0,
            "Expected an HTTPS origin with the listener port");
        let private = match self.bind.ip() {
            std::net::IpAddr::V4(ip) => ip.is_private() || ip.is_loopback()
                || ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]),
            std::net::IpAddr::V6(ip) => ip.is_unique_local() || ip.is_loopback(),
        };
        ensure!(private, "Choose a specific LAN or VPN address");
        Ok(())
    }
}

pub(super) struct Listener {
    pub origin: String,
    socket: TcpListener,
    tls: Option<TlsAcceptor>,
}

// Rotate persistent connections without interrupting a request in progress.
macro_rules! serve {
    ($server:expr, $stream:expr, $service:expr) => {{
        let connection = $server.serve_connection(TokioIo::new($stream), $service);
        tokio::pin!(connection);
        if timeout(Duration::from_secs(75), &mut connection).await.is_err() {
            connection.as_mut().graceful_shutdown();
            let _ = timeout(Duration::from_secs(75), connection).await;
        }
    }};
}

impl Listener {
    pub fn bind(dir: &Path) -> Result<Self> {
        let file = dir.join("remote.json");
        let (addr, origin, tls) = if file.try_exists()? {
            let lan: Lan = serde_json::from_slice(&fs::read(file)?)?;
            lan.validate()?;
            let pem = |name: &str| fs::File::open(dir.join(name)).map(BufReader::new);
            let certs = rustls_pemfile::certs(&mut pem("remote.pem")?).collect::<std::io::Result<Vec<_>>>()?;
            let key = rustls_pemfile::private_key(&mut pem("remote-key.pem")?)?.context("Missing TLS key")?;
            let config = ServerConfig::builder().with_no_client_auth().with_single_cert(certs, key)?;
            (lan.bind, lan.origin, Some(TlsAcceptor::from(Arc::new(config))))
        } else {
            ("127.0.0.1:7423".parse()?, "http://127.0.0.1:7423".to_owned(), None)
        };
        let socket = std::net::TcpListener::bind(addr)?;
        socket.set_nonblocking(true)?;
        Ok(Self { socket: TcpListener::from_std(socket)?, origin, tls })
    }

    pub async fn run(self, tx: Sender<Message>, generation: u64) {
        let mut tasks = JoinSet::new();
        let origin: Arc<str> = self.origin.into();
        let transfers = Arc::new(tokio::sync::Semaphore::new(2));
        loop {
            tokio::select! {
                _ = tasks.join_next(), if !tasks.is_empty() => {}
                result = self.socket.accept(), if tasks.len() < 8 => {
                    let Ok((stream, peer)) = result else {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        continue;
                    };
                    let (origin, tls, tx) = (origin.clone(), self.tls.clone(), tx.clone());
                    let transfers = transfers.clone();
                    tasks.spawn(async move {
                        // Reuse a browser connection across refreshes; bound idle connections.
                        let service = service_fn(move |req| {
                            let (origin, tx, transfers) = (origin.clone(), tx.clone(), transfers.clone());
                            async move {
                                let result = handle(req, &origin, generation, peer, tx, transfers).await;
                                Ok::<_, Infallible>(response(result.unwrap_or_else(|_| Reply::Error(400))))
                            }
                        });
                        let mut server = http1::Builder::new();
                        server.max_buf_size(32768).timer(TokioTimer::new())
                            .header_read_timeout(Duration::from_secs(15));
                        if let Some(tls) = tls {
                            if let Ok(Ok(socket)) = timeout(Duration::from_secs(8), tls.accept(stream)).await {
                                serve!(server, socket, service);
                            }
                        } else {
                            serve!(server, stream, service);
                        }
                    });
                }
            }
        }
    }
}

fn response(reply: Reply) -> Response<Full<Bytes>> {
    let mut b = Response::builder()
        .header("Cache-Control", "no-store")
        .header("Referrer-Policy", "no-referrer")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .header("X-Frame-Options", "DENY")
        .header("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; manifest-src 'self'; worker-src 'self'");
    let (kind, body) = match reply {
        Reply::Json(value) => ("application/json", Bytes::from(value.to_string())),
        Reply::Static(kind, data) => (kind, Bytes::from_static(data)),
        Reply::File(data) => {
            b = b.header("Content-Disposition", "attachment");
            ("application/octet-stream", data)
        }
        Reply::Error(code) => {
            b = b.status(code);
            ("text/plain", Bytes::new())
        }
    };
    b.header("Content-Type", kind).body(Full::new(body)).unwrap()
}

fn allowed(req: &Request<impl Sized>, origin: &str) -> bool {
    let h = req.headers();
    let host = origin.split_once("://").map(|(_, h)| h);
    req.uri().authority().is_none() && req.uri().query().is_none()
        && h.get("host").and_then(|x| x.to_str().ok()) == host
        && (req.method() == "GET" || (req.method() == "POST"
            && h.get("origin").is_some_and(|x| x == origin)
            && h.get("x-nexssh").is_some_and(|x| x == "1")))
}

async fn handle(req: Request<Incoming>, origin: &str, generation: u64,
                peer: SocketAddr, tx: Sender<Message>, transfers: Arc<tokio::sync::Semaphore>) -> Result<Reply> {
    if !allowed(&req, origin) { return Ok(Reply::Error(403)); }
    if req.method() == "GET" {
        return Ok(match req.uri().path() {
            "/" => Reply::Static("text/html; charset=utf-8", include_bytes!("web/index.html")),
            "/app.js" => Reply::Static("text/javascript; charset=utf-8", include_bytes!("web/app.js")),
            "/app.css" => Reply::Static("text/css", include_bytes!("web/app.css")),
            "/sw.js" => Reply::Static("text/javascript", include_bytes!("web/sw.js")),
            "/manifest.webmanifest" => Reply::Static("application/manifest+json", include_bytes!("web/manifest.webmanifest")),
            "/logo.png" => Reply::Static("image/png", include_bytes!("../../../ui/src/assets/logo.png")),
            _ => Reply::Error(404),
        });
    }
    let token = req.headers().get("authorization").and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer ")).unwrap_or("").to_owned();
    let upload = req.uri().path() == "/upload";
    if !upload && req.uri().path() != "/api" { return Ok(Reply::Error(404)); }
    let (parts, body) = req.into_parts();
    let mut body = Some(body);
    let command: Command = if upload {
        let metadata = parts.headers.get("x-file").context("Missing metadata")?;
        serde_json::from_slice(&STANDARD.decode(metadata.as_bytes())?)?
    } else {
        let data = Limited::new(body.take().unwrap(), 16384).collect().await.map_err(|_| anyhow::anyhow!("body"))?;
        serde_json::from_slice(&data.to_bytes())?
    };
    ensure!(upload == (command.op == "upload"), "Invalid route");
    let (send, recv) = oneshot::channel();
    tx.try_send(Message::Remote(Box::new(Call {
        generation, token, peer: peer.ip().to_string(), command, send,
    }))).map_err(|_| anyhow::anyhow!("closed"))?;
    match timeout(Duration::from_secs(4), recv).await?? {
        super::Action::Reply(reply) => Ok(reply),
        super::Action::Files(job) => {
            let Ok(_permit) = transfers.try_acquire() else { return Ok(Reply::Error(429)); };
            let payload = if upload {
                match Limited::new(body.take().unwrap(), LIMIT).collect().await {
                    Ok(data) => data.to_bytes(),
                    Err(_) => return Ok(Reply::Error(413)),
                }
            } else { Bytes::new() };
            job.run(payload).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_origin_and_custom_header_required() {
        let origin = "http://127.0.0.1:7423";
        let request = |host: &str, from: &str, flag: &str| Request::post("/api")
            .header("host", host).header("origin", from).header("x-nexssh", flag).body(()).unwrap();
        assert!(allowed(&request("127.0.0.1:7423", origin, "1"), origin));
        assert!(!allowed(&request("localhost:7423", origin, "1"), origin));
        assert!(!allowed(&request("127.0.0.1:7423", "https://elsewhere.invalid", "1"), origin));
        assert!(!allowed(&request("127.0.0.1:7423", origin, ""), origin));
    }
    #[test]
    fn no_plaintext_lan_or_wildcard() {
        let lan = |ip: &str, origin: &str| Lan { bind: ip.parse().unwrap(), origin: origin.into() };
        assert!(lan("192.168.0.8:7423", "https://pc.example:7423").validate().is_ok());
        assert!(lan("192.168.0.8:7423", "http://pc.example:7423").validate().is_err());
        assert!(lan("0.0.0.0:7423", "https://pc.example:7423").validate().is_err());
    }
}
