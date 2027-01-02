use super::*;
use agents::{ActivityStatus, Agents, Event, local};
use nexssh_core::exec::ExecStream;
use std::fmt::Write;
type AgentUi = Integration;
include!("shared/agent_commands.rs");
use dialogs::Kind;
use std::collections::HashMap;

pub(super) struct Integration {
    pub controller: Arc<Agents>,
    pub tunnel: secure_tunnel::Tunnel,
    pub state: secure_tunnel::Status,
    pub status: Box<agents::Status>,
    opened: HashMap<u64, SessionId>,
    transcripts: HashMap<u64, Transcript>,
    pub hidden: bool,
}
impl Integration {
    pub fn new(
        core: &Arc<Core>,
        runtime: &tokio::runtime::Runtime,
        tx: &Sender<Message>,
        prefs: &serde_json::Value,
    ) -> Self {
        let controller = Arc::new(Agents::default());
        let (sender, events) = std::sync::mpsc::channel();
        let host = agents::Host::new(core.clone(), &controller, sender);
        let tx = tx.clone();
        std::thread::spawn(move || {
            for event in events {
                if tx.try_send(Message::Agents(event)).is_err() {
                    break;
                }
            }
        });
        let _guard = runtime.enter();
        controller.init(&host, prefs);
        let tunnel = secure_tunnel::Tunnel::new(
            core.clone(),
            controller.clone(),
            prefs["agentsEnabled"] == true && prefs["tunnelAutoStart"] == true,
        );
        Self {
            status: Box::new(controller.status()),
            controller,
            tunnel,
            state: Default::default(),
            opened: HashMap::new(),
            transcripts: HashMap::new(),
            hidden: false,
        }
    }
    pub fn shutdown(&mut self) {
        self.controller.apply(&serde_json::Value::Null);
        self.tunnel.shutdown()
    }
    pub fn failed(&mut self, tab: SessionId, error: String) {
        self.opened.retain(|id, t| {
            if *t != tab {
                return true;
            }
            self.controller.open_failed(*id, error.clone());
            false
        });
    }
}
impl Client {
    pub fn sync_tab_view(&self) {
        self.integration.controller.set_view(
            self.tabs
                .iter()
                .filter_map(|t| {
                    Some(agents::TabView {
                        id: t.id,
                        slot: t.slot,
                        server: t.server.as_ref()?.id.clone(),
                        active: self.active == Some(t.id),
                    })
                })
                .collect(),
        );
    }
    pub fn tab_label(&self, id: Option<u64>) -> String {
        let Some(t) = self.tabs.iter().find(|t| Some(t.id) == id) else {
            return String::new();
        };
        let Some(s) = t.server.as_ref() else {
            return String::new();
        };
        let tabs = self
            .tabs
            .iter()
            .filter(|x| x.server.as_ref().is_some_and(|p| p.id == s.id))
            .collect::<Vec<_>>();
        let count = tabs.len();
        if count <= 1 {
            return String::new();
        }
        let pos = tabs.iter().position(|x| x.id == t.id).unwrap_or_default() + 1;
        if self.english {
            format!(" · Tab {pos} of {count}")
        } else {
            format!(" · Вкладка {pos} из {count}")
        }
    }
    pub fn agent_tab_closed(&mut self, id: SessionId) {
        self.integration.controller.close_ssh_tab(id);
        self.integration.controller.local.close(id);
        self.integration.failed(id, "Tab closed".into());
    }
    pub fn update_agent_config(&mut self) {
        let _guard = self.runtime.enter();
        self.integration.controller.apply(&self.options.value);
        if !self.options.boolean("agentsEnabled") && self.integration.status.enabled {
            self.integration.tunnel.send(secure_tunnel::Action::Stop);
            self.core.sessions.revoke_server_sudo(None);
        }
        if !self.options.boolean("tunnelAutoStart") {
            self.integration
                .tunnel
                .send(secure_tunnel::Action::CancelStartup)
        }
    }
    fn local_target(
        &mut self,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<local::Target, String> {
        let scope = self.integration.controller.local.scope();
        if !cfg!(windows) || !self.options.boolean("agentsEnabled") || scope.mode.is_off() {
            return Err(local::DISABLED.into());
        }
        if scope.revision != revision {
            return Err(local::REVOKED.into());
        }
        let live = |t: &&Tab| {
            t.local_shell.is_some()
                && matches!(
                    t.status,
                    SessionStatus::Connected | SessionStatus::Connecting
                )
        };
        let existing = if let Some(id) = scope.tab {
            Some(
                self.tabs
                    .iter()
                    .find(|t| t.id == id)
                    .filter(live)
                    .ok_or(local::REVOKED)?,
            )
        } else {
            self.current()
                .filter(live)
                .or_else(|| self.tabs.iter().rev().find(live))
        };
        let tab = if let Some(t) = existing {
            t
        } else {
            let n = self.tabs.len();
            self.hub.background = self.background_open();
            self.connect(None, None, w, cx);
            self.hub.background = false;
            self.tabs.get(n).filter(live).ok_or(local::DISABLED)?
        };
        self.integration.controller.local.claim(revision, tab.id)?;
        Ok(local::Target {
            id: tab.id,
            title: tab.title.clone(),
            shell: tab
                .local_shell
                .as_ref()
                .ok_or(local::REVOKED)?
                .command
                .clone(),
        })
    }
    fn open_for_agent(
        &mut self,
        open: &agents::Open,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<SessionId, String> {
        let mut server = self
            .core
            .store
            .get(&open.server_id)
            .filter(|s| !s.agents.is_off())
            .ok_or("Sharing disabled")?;
        let start = self.options.value["connectionRules"]["agentStartup"][&server.id] == true;
        if !start {
            server.startup_commands = None;
        }
        let existing = self
            .tabs
            .iter()
            .filter(|t| {
                t.server.as_ref().is_some_and(|s| s.id == server.id)
                    && open.tab.is_none_or(|id| t.id == id)
            })
            .min_by_key(|t| match t.status {
                SessionStatus::Connected => 0,
                SessionStatus::Connecting => 1,
                _ => 2,
            });
        if let Some(t) = existing {
            if matches!(
                t.status,
                SessionStatus::Connected | SessionStatus::Connecting
            ) {
                return Ok(t.id);
            }
            if t.pending_target.is_some() {
                return self
                    .resume_target(t.id, false, !start, w, cx)
                    .ok_or_else(|| "Could not restore SSH tab".into());
            }
            if t.pending_target.is_none() && t.status == SessionStatus::Disconnected {
                self.core
                    .sessions
                    .reconnect_ssh(t.id, server)
                    .map_err(|e| e.to_string())?;
                return Ok(t.id);
            }
        }
        if open.tab.is_some() {
            return Err("The approved SSH tab was closed.".into());
        }
        let n = self.tabs.len();
        self.hub.background = self.background_open();
        self.connect(Some(server), None, w, cx);
        self.hub.background = false;
        self.tabs
            .get(n)
            .map(|t| t.id)
            .ok_or_else(|| "Could not open tab".into())
    }
    // S3 uses a profile tag rather than a core SSH session. Resolve it again
    // when a bucket is reopened, or a duplicate tab becomes active.
    pub(crate) fn bind_s3_activity(&mut self) {
        let find = |tag: &str| {
            self.tabs
                .iter()
                .filter(|t| {
                    t.bucket
                        .as_ref()
                        .is_some_and(|b| Some(b.profile.id.as_str()) == tag.strip_prefix("s3:"))
                })
                .max_by_key(|t| Some(t.id) == self.active)
                .map(|t| t.id)
        };
        for a in &mut self.integration.status.activity {
            if a.tool.starts_with("s3_") {
                a.session_id = find(&a.server_id)
            }
        }
        for r in &mut self.integration.status.requests {
            if r.tool.starts_with("s3_") {
                r.tab = find(&r.server_id)
            }
        }
    }
    pub(crate) fn agent_event(&mut self, event: Event, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Status(status) => {
                self.hub.dirty = true;
                let changed = status
                    .activity
                    .iter()
                    .filter(|a| {
                        a.status == ActivityStatus::Done
                            && matches!(
                                a.tool.as_str(),
                                "s3_create_text" | "s3_upload" | "s3_delete_object"
                            )
                    })
                    .any(|a| {
                        self.current()
                            .and_then(|t| t.bucket.as_ref())
                            .is_some_and(|b| b.profile.tag() == a.server_id)
                            && !self
                                .integration
                                .status
                                .activity
                                .iter()
                                .any(|old| old.id == a.id && old.status == ActivityStatus::Done)
                    });
                self.integration.status = status;
                self.bind_s3_activity();
                if changed && self.modal.is_none() {
                    self.refresh_bucket(w, cx)
                }
                if self.active.is_none()
                    && self.modal.is_none()
                    && self.options.boolean("showAgentCommands")
                    && let Some(a) = self.integration.status.activity.first().filter(|a| {
                        a.tool.starts_with("s3_")
                            && matches!(a.status, ActivityStatus::Waiting | ActivityStatus::Running)
                    })
                    && let Some(p) = self
                        .buckets
                        .iter()
                        .find(|p| p.tag() == a.server_id)
                        .cloned()
                {
                    self.open_bucket(p, false, w, cx);
                    self.bind_s3_activity();
                }
                self.integration
                    .transcripts
                    .retain(|id, _| self.integration.status.activity.iter().any(|a| a.id == *id));
                if matches!(self.modal.as_ref().map(|m|&m.kind),Some(Kind::Permission(req)) if !self.integration.status.requests.iter().any(|r|r.id==req.id))
                {
                    self.modal = None;
                    w.focus(&self.focus)
                }
                let opens = self.integration.controller.status().opens;
                self.integration
                    .opened
                    .retain(|id, _| opens.iter().any(|o| o.id == *id));
                for open in opens {
                    if self.integration.opened.contains_key(&open.id) {
                        continue;
                    }
                    match self.open_for_agent(&open, w, cx) {
                        Ok(id) => {
                            if open.interactive
                                && let Some(t) = self.tabs.iter_mut().find(|t| t.id == id)
                                && !t.interactive_agent
                            {
                                t.interactive_agent = true;
                                if t.server.as_ref().is_some_and(|s| {
                                    s.resource_monitoring
                                        == nexssh_core::model::ResourceMonitoring::Auto
                                }) {
                                    self.metrics.retain(|key| key != id);
                                    if self.active.is_none() || self.active == Some(id) {
                                        self.monitor_active();
                                    }
                                }
                            }
                            self.integration.opened.insert(open.id, id);
                            self.integration.controller.opened(open.id, id);
                        }
                        Err(e) => self.integration.controller.open_failed(open.id, e),
                    }
                }
                self.next_prompt(w, cx)
            }
            Event::OpenLocal { revision, answer } => {
                if !answer.is_closed() {
                    let _ = answer.send(self.local_target(revision, w, cx));
                }
            }
            Event::Attention => self.hub.dirty = true,
            Event::Output {
                id,
                stream,
                bytes,
                truncated,
            } => self.integration.append(id, stream, bytes, truncated),
            crate::agents::Event::Read(request) => {
                let server = request["serverId"].as_str().unwrap_or("");
                let tabs = self
                    .tabs
                    .iter()
                    .filter(|t| t.server.as_ref().map(|s| s.id.as_str()) == Some(server))
                    .collect::<Vec<_>>();
                let requested = request["tab"].as_u64();
                let selected = if let Some(slot) = request["slot"].as_u64() {
                    tabs.iter().find(|t| t.slot == slot).copied()
                } else if let Some(index) = requested {
                    tabs.get(index.saturating_sub(1) as usize).copied()
                } else {
                    self.current()
                        .filter(|t| t.server.as_ref().map(|s| s.id.as_str()) == Some(server))
                        .or_else(|| tabs.last().copied())
                };
                let screen = selected.map(|tab| {
                    let terminal = tab.term.lock().unwrap();
                    let screen = terminal.parser.screen();
                    let (rows, cols) = screen.size();
                    let (row, col) = screen.cursor_position();
                    let mut result = crate::agents::Screen {
                        title: tab.title.clone(),
                        status: match tab.status {
                            SessionStatus::Connected => "connected",
                            SessionStatus::Connecting => "connecting",
                            _ => "disconnected",
                        }
                        .into(),
                        tab: tabs.iter().position(|t| t.token == tab.token).unwrap_or(0) as u32 + 1,
                        tabs: tabs.len() as u32,
                        cols: u32::from(cols.get()),
                        rows: u32::from(rows.get()),
                        cursor_row: u32::from(row) + 1,
                        cursor_col: u32::from(col) + 1,
                        alternate: screen.alternate_screen(),
                        above: screen.scrollback_len() as u32,
                        from: 1,
                        total: 0,
                        text: String::new(),
                    };
                    result.text = terminal.history(
                        request["lines"]
                            .as_u64()
                            .map_or(rows.get() as usize, |n| n.clamp(1, 5000) as usize),
                    );
                    result.total = result.text.lines().count() as u32;
                    result
                });
                self.integration.controller.screen_read(
                    request["id"].as_u64().unwrap_or(0),
                    screen,
                    Some(
                        if requested.is_some() {
                            "noSuchTab"
                        } else {
                            "noTab"
                        }
                        .into(),
                    ),
                );
            }
        }
        cx.notify()
    }
}
