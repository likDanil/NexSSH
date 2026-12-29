use super::{Access, Action, Command, Reply, ssh};
use crate::{Client, SessionStatus, dialogs::Kind, secure_tunnel::Action as Tunnel};
use gpui::{Context, Window};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Weak};
use tokio::sync::oneshot;

impl Client {
    pub(super) fn remote_profiles(&self, access: Access, tabs: &mut Vec<Value>) {
        if !access.connect {
            return;
        }
        let open: HashSet<_> = tabs
            .iter()
            .filter_map(|t| t["profile"].as_str().map(str::to_owned))
            .collect();
        let mut add = |kind: &str, id: String, name: &str| {
            if !open.contains(&id) {
                tabs.push(json!({"id":id,"profile":id,"name":name,"type":kind,"online":false,"saved":true}));
            }
        };
        if access.terminal || access.files {
            for s in &self.servers.servers {
                add(
                    "SSH",
                    format!("ssh:{}", s.id),
                    if s.name.is_empty() { &s.host } else { &s.name },
                );
            }
        }
        if access.files {
            for p in &self.buckets {
                add("S3", format!("s3:{}", p.id), &p.name);
            }
        }
    }

    pub(super) fn remote_connect(
        &mut self,
        c: &Command,
        access: Access,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Reply {
        // Resolve on the PC. A phone cannot supply a host, credentials or a local shell.
        if self
            .modal
            .as_ref()
            .is_some_and(|m| !matches!(m.kind, Kind::Settings))
        {
            return Reply::Error(423);
        }
        if let Some(id) = c
            .profile
            .strip_prefix("ssh:")
            .filter(|_| access.terminal || access.files)
        {
            let Some(profile) = self.core.store.get(id) else {
                return Reply::Error(404);
            };
            if let Some(tab) = self.tabs.iter().find(|t| {
                t.remote
                    && t.local_shell.is_none()
                    && t.server.as_ref().is_some_and(|s| s.id == id)
                    && (c.tab == c.profile || c.tab == t.slot.to_string())
            }) {
                if !ssh(tab)
                    && (tab.pending_target.is_some() || tab.status != SessionStatus::Connecting)
                {
                    self.retry(tab.id, false, w, cx);
                }
            } else if c.tab == c.profile {
                self.connect(Some(profile), None, w, cx);
            } else {
                return Reply::Error(404);
            }
        } else if let Some(id) = c.profile.strip_prefix("s3:").filter(|_| access.files) {
            let Some(profile) = self.buckets.iter().find(|p| p.id == id).cloned() else {
                return Reply::Error(404);
            };
            if c.text.is_empty() {
                self.open_bucket(profile, false, w, cx);
            } else {
                let Some(tab) = self.tabs.iter().find(|t| {
                    t.slot.to_string() == c.tab
                        && t.bucket.as_ref().is_some_and(|b| {
                            b.profile.id == id
                                && b.remote_catalog()
                                    .is_some_and(|names| names.contains(&c.text))
                        })
                }) else {
                    return Reply::Error(409);
                };
                self.select(Some(tab.id), w, cx);
                self.s3_browse(c.text.clone(), w, cx);
            }
        } else {
            return Reply::Error(403);
        }
        cx.notify();
        Reply::Json(json!({}))
    }

    pub(super) fn tunnel_state(&self) -> Value {
        let state = &self.integration.state;
        let sessions: Vec<_> = self.tabs.iter().filter(|t| ssh(t)).map(|t| {
            let profile = t.server.as_ref().unwrap();
            let inactive: Vec<_> = profile.forwards.iter()
                .filter(|rule| !t.forwards.iter().any(|f| f.spec == **rule))
                .map(|rule| json!({"spec":rule,"description":rule.describe()})).collect();
            json!({"tab":t.slot.to_string(),"name":t.title,"active":t.forwards,"inactive":inactive})
        }).collect();
        json!({"phase":state.phase,"failed":!state.error.is_empty(),
            "configured":!state.id.is_empty() && !state.version.is_empty(),
            "running":self.integration.status.running,"auto":self.options.boolean("tunnelAutoStart"),
            "sessions":sessions})
    }

    pub(super) fn remote_tunnel(&mut self, c: &Command, cx: &mut Context<Self>) -> Reply {
        let state = &self.integration.state;
        match c.text.as_str() {
            "autoOn" | "autoOff" => self.patch(
                "tunnelAutoStart",
                if c.text == "autoOn" { "true" } else { "false" },
            ),
            "stop" => self.integration.tunnel.send(Tunnel::Stop),
            "start" | "restart" => {
                if state.phase == "tunnel.working"
                    || state.id.is_empty()
                    || state.version.is_empty()
                    || !self.options.boolean("agentsEnabled")
                    || !self.integration.status.running
                {
                    return Reply::Error(409);
                }
                if c.text == "restart" {
                    self.integration.tunnel.send(Tunnel::Stop);
                }
                self.integration
                    .tunnel
                    .send(Tunnel::Link(state.id.clone(), Default::default()));
            }
            _ => return Reply::Error(400),
        }
        cx.notify();
        Reply::Json(json!({}))
    }

    pub(super) fn remote_forward(
        &self,
        c: Command,
        send: oneshot::Sender<Action>,
        lease: Weak<()>,
    ) {
        let fail = |tx: oneshot::Sender<Action>, code| {
            let _ = tx.send(Action::Reply(Reply::Error(code)));
        };
        let Some(t) = self
            .tabs
            .iter()
            .find(|t| ssh(t) && t.slot.to_string() == c.tab)
        else {
            return fail(send, 404);
        };
        let Some(mut rule) = c.rule else {
            return fail(send, 400);
        };
        let active = t.forwards.iter().any(|f| f.id == c.id && f.spec == rule);
        let saved = t.server.as_ref().unwrap().forwards.contains(&rule);
        match c.text.as_str() {
            "start" if saved && !t.forwards.iter().any(|f| f.spec == rule) => {}
            "stop" | "restart" if active => {}
            "port"
                if active
                    && matches!(rule.bind_host.as_str(), "127.0.0.1" | "::1" | "localhost") =>
            {
                let Some(port) = c.port.filter(|p| *p >= 1024 && *p != rule.bind_port) else {
                    return fail(send, 400);
                };
                rule.bind_port = port;
            }
            _ => return fail(send, 409),
        }
        let core = self.core.clone();
        let id = t.id;
        self.runtime.spawn(async move {
            if send.is_closed() || lease.upgrade().is_none() {
                return;
            }
            let ok = if c.text == "port" {
                // Keep the original listener if the new port is occupied.
                core.sessions.add_forward(id, rule).await.is_ok()
                    && core.sessions.remove_forward(id, c.id).is_ok()
            } else {
                (c.text == "start" || core.sessions.remove_forward(id, c.id).is_ok())
                    && (c.text == "stop" || core.sessions.add_forward(id, rule).await.is_ok())
            };
            let _ = send.send(Action::Reply(if ok {
                Reply::Json(json!({}))
            } else {
                Reply::Error(409)
            }));
        });
    }
}
