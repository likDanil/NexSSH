//! NexSSH Remote shares the active client's sessions. No background polling on the PC.
mod http;
mod files;
mod settings;
mod trusted;
mod controls;

use crate::{Client, SessionStatus, Tab, agents, transfers::Endpoint};
use bytes::Bytes;
use gpui::Context;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::{Duration, Instant}};
use tokio::sync::oneshot;

const LIMIT: usize = 8 * 1024 * 1024;
const PAIR: Duration = Duration::from_secs(90);
const IDLE: Duration = Duration::from_secs(15 * 60);
const LIFETIME: Duration = Duration::from_secs(8 * 3600);

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Command {
    op: String,
    tab: String,
    text: String,
    path: String,
    name: String,
    id: u64,
    offset: usize,
    profile: String,
    rule: Option<crate::ForwardSpec>,
    port: Option<u16>,
}

pub(crate) struct Call {
    generation: u64,
    token: String,
    peer: String,
    command: Command,
    send: oneshot::Sender<Action>,
}

enum Reply {
    Error(u16),
    Json(Value),
    Cookie(Value, String),
    File(Bytes),
    Static(&'static str, &'static [u8]),
}
enum Action {
    Reply(Reply),
    Files(Box<files::Job>),
}

#[derive(Default, Clone, Copy, Deserialize, serde::Serialize)]
#[serde(default)]
struct Access {
    terminal: bool,
    files: bool,
    approvals: bool,
    connect: bool,
    tunnels: bool,
}

struct Device {
    name: String,
    saved_id: Option<String>,
    issue_key: Option<String>,
    token: String,
    code: String,
    peer: String,
    created: Instant,
    last: Instant,
    access: Option<Access>,
    lease: Arc<()>,
}
impl Device {
    fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.created) >= if self.access.is_some() { LIFETIME } else { PAIR }
            || now.duration_since(self.last) >= IDLE
    }
}

#[derive(Default)]
pub(crate) struct Panel {
    path: std::path::PathBuf,
    saved: Vec<trusted::Saved>,
    store_failed: bool,
    remember: bool,
    task: Option<tokio::task::JoinHandle<()>>,
    generation: u64,
    origin: String,
    qr: Option<Arc<qrcodegen::QrCode>>,
    device: Option<Device>,
    grant: Access,
    error: String,
    last_pair: Option<Instant>,
}

impl Panel {
    pub fn stop(&mut self) {
        self.error.clear();
        if let Some(task) = self.task.take() { task.abort(); }
        self.generation = self.generation.wrapping_add(1);
        self.device = None;
        self.grant = Access::default();
        self.remember = false;
        self.qr = None;
        self.last_pair = None;
    }

    fn pair(&mut self, peer: &str, now: Instant) -> Reply {
        if self.device.is_some() { return Reply::Error(409); }
        if self.last_pair.is_some_and(|t| now.duration_since(t) < Duration::from_secs(3)) {
            return Reply::Error(429);
        }
        let Some(token) = trusted::secret() else { return Reply::Error(503); };
        let Ok(random) = getrandom::u64() else { return Reply::Error(503); };
        let code = format!("{:06}", random % 1_000_000);
        let reply = Reply::Json(json!({"code":code,"token":token}));
        self.last_pair = Some(now);
        self.grant = Access::default();
        self.remember = false;
        self.device = Some(Device {
            name: String::new(), saved_id: None, issue_key: None,
            token, code, peer: peer.to_owned(), created: now, last: now, access: None, lease: Arc::new(()),
        });
        reply
    }

    fn decide(&mut self, code: &str, allow: bool) {
        let Some(device) = self.device.as_ref().filter(|d| d.code == code) else { return };
        if !allow || device.expired(Instant::now()) {
            self.device = None;
        } else if device.access.is_none() {
            if self.remember && let Err(e) = self.remember_current() {
                self.error = e.to_string();
                return;
            }
            let Some(device) = &mut self.device else { return; };
            device.access = Some(self.grant);
            device.last = Instant::now();
        }
    }

    fn authenticate(&mut self, token: &str, peer: &str, now: Instant) -> Option<&mut Device> {
        let device = self.device.as_mut()?;
        if device.expired(now) || device.token != token || device.peer != peer { return None; }
        device.last = now;
        Some(device)
    }
}

fn ssh(tab: &Tab) -> bool {
    tab.remote && tab.server.is_some() && tab.local_shell.is_none() && tab.bucket.is_none()
        && tab.pending_target.is_none() && tab.status == SessionStatus::Connected
}

impl Client {
    pub(crate) fn remote_call(&mut self, call: Call, w: &mut gpui::Window, cx: &mut Context<Self>) {
        if call.send.is_closed() || self.remote_panel.task.is_none()
            || self.remote_panel.generation != call.generation { return; }
        let now = Instant::now();
        let panel = &mut self.remote_panel;
        if panel.device.as_ref().is_some_and(|d| d.expired(now)) {
            panel.device = None;
            cx.notify();
        }
        let command = call.command;
        let pairing = matches!(command.op.as_str(), "pair" | "resume");
        let reply = if command.op == "pair" {
            let result = panel.pair(&call.peer, now);
            if matches!(result, Reply::Json(_)) {
                if let Some(d) = &mut panel.device { d.name = command.name; }
                cx.notify();
            }
            result
        } else if command.op == "resume" {
            let result = panel.resume(&call.token, &call.peer, now);
            if !matches!(result, Reply::Error(401 | 409)) { cx.notify(); }
            result
        } else if let Some(device) = panel.authenticate(&call.token, &call.peer, now) {
            let lease = Arc::downgrade(&device.lease);
            if command.op == "logout" {
                let saved = device.saved_id.clone();
                let ok = saved.as_deref().is_none_or(|id| panel.forget(id));
                cx.notify();
                if ok {
                    panel.device = None;
                    if saved.is_some() { Reply::Cookie(json!({}), String::new()) }
                    else { Reply::Json(json!({})) }
                } else { Reply::Error(503) }
            } else if let Some(access) = device.access {
                match command.op.as_str() {
                    "state" => {
                        let remembered = device.saved_id.is_some();
                        let cookie = device.issue_key.take();
                        let mut data = self.remote_state(access);
                        data["remembered"] = remembered.into();
                        match cookie {
                            Some(key) => Reply::Cookie(data, key),
                            None => Reply::Json(data),
                        }
                    }
                    "connect" if access.connect => self.remote_connect(&command, access, w, cx),
                    "tunnel" if access.tunnels => self.remote_tunnel(&command, cx),
                    "forward" if access.tunnels => {
                        self.remote_forward(command, call.send, lease);
                        return;
                    }
                    "terminal" | "write" if access.terminal => self.remote_terminal(&command),
                    "allow" | "deny" if access.approvals => {
                        if self.integration.controller.answer_remote(command.id, command.op == "allow") {
                            Reply::Json(json!({}))
                        } else { Reply::Error(409) }
                    }
                    "list" | "download" | "upload" if access.files => {
                        let Some(endpoint) = self.remote_endpoint(&command.tab) else {
                            let _ = call.send.send(Action::Reply(Reply::Error(404)));
                            return;
                        };
                        let job = files::Job { core: self.core.clone(), endpoint, command, lease };
                        let _ = call.send.send(Action::Files(Box::new(job)));
                        return;
                    }
                    _ => Reply::Error(403),
                }
            } else if command.op == "state" {
                Reply::Json(json!({"pending":device.code}))
            } else { Reply::Error(403) }
        } else { Reply::Error(401) };
        if pairing && matches!(reply, Reply::Json(_)) && let Some(m) = &mut self.modal {
            m.remote_qr = false;
        }
        let _ = call.send.send(Action::Reply(reply));
    }

    fn remote_state(&self, access: Access) -> Value {
        let mut tabs = Vec::new();
        for tab in &self.tabs {
            if let Some(s) = &tab.bucket {
                if access.files && (s.store.is_some() || access.connect) {
                    tabs.push(json!({"id":tab.slot.to_string(),"name":tab.title,"type":"S3",
                        "profile":access.connect.then(|| format!("s3:{}",s.profile.id)),
                        "connecting":s.connecting(),"buckets":access.connect.then(|| s.remote_catalog()),
                        "root":s.profile.prefix,"online":s.store.is_some(),"writable":s.profile.writable()}));
                }
            } else if tab.server.is_some() && tab.remote && tab.local_shell.is_none() {
                let online = ssh(tab);
                let metrics = self.metrics.summary(tab.id, self.english, false).filter(|_| online).map(|m|
                    json!({"cpu":m.cpu,"memory":m.memory,"disk":m.disk,"network":m.network,
                           "uptime":m.uptime,"graph":m.graph}));
                tabs.push(json!({"id":tab.slot.to_string(),"name":tab.title,"type":"SSH",
                    "profile":(access.connect && (access.terminal || access.files)).then(|| format!("ssh:{}",tab.server.as_ref().unwrap().id)),
                    "connecting":tab.status == SessionStatus::Connecting && tab.pending_target.is_none(),
                    "online":online,"metrics":metrics,"root":"","writable":true}));
            }
        }
        self.remote_profiles(access, &mut tabs);
        let status = &self.integration.status;
        let requests: Vec<_> = status.requests.iter()
            .filter(|r| access.approvals && r.tool != agents::local::TOOL && r.expires > Instant::now())
            .map(|r| json!({"id":r.id,"agent":r.agent,"server":r.server_name,"tab":self.tab_label(r.tab),
                "tool":r.tool,"detail":r.detail,"preview":r.preview,
                "seconds":r.expires.saturating_duration_since(Instant::now()).as_secs()})).collect();
        let activity: Vec<_> = status.activity.iter().filter(|a| a.tool != agents::local::TOOL)
            .take(24).map(|a| json!({"id":a.id,"at":a.at,"agent":a.agent,
                "server":a.server_name,"tool":a.tool,"status":a.status})).collect();
        json!({"tabs":tabs, "access":access, "requests":requests, "activity":activity,
            "tunnel":access.tunnels.then(|| self.tunnel_state()),
            "transfers":if access.files { crate::detached::remote_transfers() } else { vec![] },
            "english":self.english})
    }

    fn remote_terminal(&self, c: &Command) -> Reply {
        let Some(tab) = self.tabs.iter().find(|t| t.slot.to_string() == c.tab && ssh(t))
            else { return Reply::Error(404); };
        if c.op == "write" {
            let data = match c.text.as_str() {
                "\u{3}" => vec![3],
                "" => vec![b'\r'],
                text if text.len() <= 4096 && !text.chars().any(char::is_control) => {
                    let mut bytes = text.as_bytes().to_vec();
                    bytes.push(b'\r');
                    bytes
                }
                _ => return Reply::Error(400),
            };
            if self.core.sessions.write(tab.id, data).is_err() { return Reply::Error(409); }
            return Reply::Json(json!({}));
        }
        let Ok(term) = tab.term.try_lock() else { return Reply::Error(503); };
        let screen = term.history(80);
        drop(term);
        Reply::Json(json!({"text":screen}))
    }

    fn remote_endpoint(&self, slot: &str) -> Option<Endpoint> {
        let tab = self.tabs.iter().find(|t| t.slot.to_string() == slot)?;
        if let Some(s) = &tab.bucket {
            return Some(Endpoint::Bucket {
                store: s.store.clone()?, root: object_store::path::Path::parse(&s.profile.prefix).ok()?,
                writable: s.profile.writable(),
            });
        }
        if !ssh(tab) { return None; }
        let profile = tab.server.as_ref()?;
        Some(Endpoint::Ssh { id:tab.id, host:profile.host.clone(), port:profile.port,
            user:profile.user.clone(), direct:false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_grants_expire_and_revocation_invalidates_file_jobs() {
        let mut panel = Panel::default();
        let now = Instant::now();
        let Reply::Json(pair) = panel.pair("phone", now) else { panic!() };
        let key = pair["token"].as_str().unwrap();
        assert!(panel.authenticate(key, "other", now).is_none());
        assert!(panel.authenticate("wrong", "phone", now).is_none());
        assert!(panel.authenticate(key, "phone", now).unwrap().access.is_none());
        assert!(panel.authenticate(key, "phone", now + PAIR).is_none());
        assert!(matches!(panel.pair("other", now), Reply::Error(409)));
        panel.decide("bad", true);
        assert!(panel.device.as_ref().unwrap().access.is_none());
        panel.decide(pair["code"].as_str().unwrap(), true);
        let now = Instant::now();
        let device = panel.authenticate(key, "phone", now).unwrap();
        let lease = Arc::downgrade(&device.lease);
        let access = device.access.unwrap();
        assert!(!access.files && !access.terminal && !access.approvals);
        assert!(panel.authenticate(key, "phone", now + IDLE).is_none());
        panel.stop();
        assert!(lease.upgrade().is_none());
        assert!(panel.authenticate(key, "phone", now).is_none());
    }
}
