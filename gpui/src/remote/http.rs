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
use ipnet::Ipv4Net;
use std::{convert::Infallible, net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket}, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::oneshot, task::JoinSet, time::timeout};
const PORT: u16 = 7423;

pub(super) fn vpn_networks(raw: &str) -> Option<Vec<Ipv4Net>> {
    let mut networks = Vec::new();
    for item in raw.split(',').map(str::trim) {
        let net = item.parse::<Ipv4Net>().ok()
            .or_else(|| item.parse::<Ipv4Addr>().ok().map(Ipv4Net::from))?;
        // Never silently expand a host with a mistyped prefix into a larger network.
        if net.addr() != net.network() || !net.network().is_private()
            || !net.broadcast().is_private() || networks.len() >= 32 {
            return None;
        }
        networks.push(net);
    }
    Some(networks)
}

#[derive(Clone, Copy)]
struct Lan {
    ip: Ipv4Addr,
    mask: Ipv4Addr,
}

impl Lan {
    fn available(self) -> bool {
        let mask = u32::from(self.mask);
        self.ip.is_private() && mask.leading_ones() == mask.count_ones()
            && (8..=31).contains(&mask.count_ones())
    }

    fn permits(self, peer: IpAddr, vpn: &[Ipv4Net]) -> bool {
        let IpAddr::V4(ip) = peer else { return false; };
        ip.is_private() && (((u32::from(ip) ^ u32::from(self.ip)) & u32::from(self.mask)) == 0
            || vpn.iter().any(|net| net.contains(&ip)))
    }

    fn detect() -> Result<Self> {
        // Ask the OS for its default source address. No datagram is sent.
        let preferred = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok().and_then(|s| {
            s.connect((Ipv4Addr::new(192, 0, 2, 1), 80)).ok()?;
            Some(s.local_addr().ok()?.ip())
        });
        if_addrs::get_if_addrs()?.into_iter()
            .filter(|i| i.is_oper_up() && !i.is_p2p())
            .filter_map(|iface| {
                let if_addrs::IfAddr::V4(v4) = iface.addr else { return None; };
                let net = Self { ip: v4.ip, mask: v4.netmask };
                net.available().then_some(net)
            })
            .max_by_key(|net| Some(IpAddr::V4(net.ip)) == preferred)
            .context("No active private IPv4 network")
    }
}

pub(super) struct Listener {
    pub origin: String,
    socket: TcpListener,
    network: Lan,
    vpn: Vec<Ipv4Net>,
}

impl Listener {
    pub fn bind(vpn: Vec<Ipv4Net>) -> Result<Self> {
        let network = Lan::detect()?;
        let addr = SocketAddr::from((network.ip, PORT));
        let socket = std::net::TcpListener::bind(addr)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            origin: format!("http://{addr}"),
            socket: TcpListener::from_std(socket)?,
            network,
            vpn,
        })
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
                    if !self.network.permits(peer.ip(), &self.vpn) { continue; }
                    let (origin, tx) = (origin.clone(), tx.clone());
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
                        let connection = server.serve_connection(TokioIo::new(stream), service);
                        tokio::pin!(connection);
                        if timeout(Duration::from_secs(75), &mut connection).await.is_err() {
                            connection.as_mut().graceful_shutdown();
                            let _ = timeout(Duration::from_secs(75), connection).await;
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
        Reply::Cookie(value, key) => {
            let age = if key.is_empty() { 0 } else { super::trusted::AGE };
            b = b.header("Set-Cookie", format!(
                "nexssh_device={key}; Max-Age={age}; Path=/nexssh/resume; HttpOnly; SameSite=Strict"
            ));
            ("application/json", Bytes::from(value.to_string()))
        }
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

// Only display fixed labels. The user agent is never used for authentication.
fn device_name(ua: &str) -> String {
    let os = [("iPhone", "iPhone"), ("iPad", "iPad"), ("Android", "Android"),
        ("Windows", "Windows"), ("Macintosh", "macOS"), ("Linux", "Linux")]
        .into_iter().find(|(tag, _)| ua.contains(tag)).map_or("Web", |(_, name)| name);
    let browser = [("YaBrowser/", "Yandex"), ("Edg", "Edge"), ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"), ("OPR/", "Opera"), ("SamsungBrowser/", "Samsung Internet"),
        ("Chrome/", "Chrome"), ("CriOS/", "Chrome"), ("Safari/", "Safari")]
        .into_iter().find(|(tag, _)| ua.contains(tag)).map(|(_, name)| name);
    browser.map_or_else(|| os.to_owned(), |b| format!("{os} · {b}"))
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
    let mut token = req.headers().get("authorization").and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer ")).unwrap_or("").to_owned();
    let upload = req.uri().path() == "/upload";
    let resume = req.uri().path() == "/nexssh/resume";
    if !upload && !resume && req.uri().path() != "/api" { return Ok(Reply::Error(404)); }
    let (parts, body) = req.into_parts();
    let mut body = Some(body);
    let mut command: Command = if upload {
        let metadata = parts.headers.get("x-file").context("Missing metadata")?;
        serde_json::from_slice(&STANDARD.decode(metadata.as_bytes())?)?
    } else {
        let data = Limited::new(body.take().unwrap(), 16384).collect().await.map_err(|_| anyhow::anyhow!("body"))?;
        serde_json::from_slice(&data.to_bytes())?
    };
    ensure!(upload == (command.op == "upload") && resume == (command.op == "resume"), "Invalid route");
    if resume {
        token = parts.headers.get_all("cookie").iter().filter_map(|s| s.to_str().ok())
            .flat_map(|s| s.split(';')).find_map(|s| s.trim().strip_prefix("nexssh_device="))
            .unwrap_or_default().to_owned();
        if token.len() != 43 { return Ok(Reply::Error(401)); }
    }
    if command.op == "pair" {
        command.name = device_name(parts.headers.get("user-agent")
            .and_then(|s| s.to_str().ok()).unwrap_or_default());
    }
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
    fn only_peers_in_the_selected_lan_can_connect() {
        let lan = Lan { ip: Ipv4Addr::new(192, 168, 0, 8), mask: Ipv4Addr::new(255, 255, 254, 0) };
        assert!(lan.available());
        for addr in ["192.168.0.8", "192.168.0.72", "192.168.1.100"] {
            assert!(lan.permits(addr.parse().unwrap(), &[]));
        }
        for addr in ["192.168.2.1", "10.0.0.1", "127.0.0.1", "203.0.113.1", "::1"] {
            assert!(!lan.permits(addr.parse().unwrap(), &[]));
        }
        for addr in ["0.0.0.0", "127.0.0.1", "169.254.1.1", "203.0.113.1"] {
            assert!(!Lan { ip: addr.parse().unwrap(), ..lan }.available());
        }
        for mask in ["0.0.0.0", "255.0.255.0", "255.255.255.255"] {
            assert!(!Lan { mask: mask.parse().unwrap(), ..lan }.available());
        }
    }

    #[test]
    fn vpn_only_adds_explicit_private_peers() {
        let lan = Lan { ip: Ipv4Addr::new(192,168,1,60), mask: Ipv4Addr::new(255,255,255,0) };
        let vpn = vpn_networks("10.7.0.2, 172.16.4.0/24").unwrap();
        for ip in ["10.7.0.2", "172.16.4.23", "192.168.1.3"] {
            assert!(lan.permits(ip.parse().unwrap(), &vpn));
        }
        for ip in ["10.7.0.3", "172.16.5.1", "203.0.113.1", "::1"] {
            assert!(!lan.permits(ip.parse().unwrap(), &vpn));
        }
        for raw in ["", "0.0.0.0/0", "10.0.0.0/7", "10.0.0.2/24", "192.168.1.1,invalid",
                    "127.0.0.1", "8.8.8.8", "::/0", "10.0.0.0/33"] {
            assert!(vpn_networks(raw).is_none(), "{raw}");
        }
    }
}
