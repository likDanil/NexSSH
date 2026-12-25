use super::*;
use dialogs::Kind;
use serde_json::{Value, json};

impl Client {
    pub(super) fn snapshot_tabs(&mut self, remember: bool) {
        let enabled = remember || self.options.text("restoreTabs") == "always";
        self.save_session_list(enabled);
    }

    pub(super) fn save_session_list(&mut self, enabled: bool) {
        self.options.value["lastTabs"] = if enabled && !self.tabs.is_empty() {
            let items=self.tabs.iter().map(|t|{
                if let Some(b)=&t.bucket{return json!({"kind":"s3","title":t.title,"target":{"bucketId":b.profile.id}})}
                let target=t.pending_target.clone().unwrap_or_else(||match &t.server{
                    Some(s) if !s.id.is_empty()=>json!({"serverId":s.id}),
                    Some(s)=>json!({"destination":s.destination()}),
                    None=>json!({"local":{"profile":self.shells.iter().find(|p|p.name==t.title).map(|p|p.id.as_str()).or(Some("custom"))}})
                });
                json!({"kind":if t.remote{"ssh"}else{"local"},"title":t.title,"target":target,"subtitle":""})
            }).collect::<Vec<_>>();
            json!({"tabs":items,"mode":self.links.exit,"reopenOnce":self.options.text("restoreTabs")=="never","active":self.tabs.iter().position(|t|Some(t.id)==self.active)})
        } else {
            Value::Null
        };
        self.save();
    }

    pub(super) fn request_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let from_tray = window_frame::restore_hidden(w);
        if !from_tray && self.options.text("closeAction") == "tray" && self.tray_available {
            if window_frame::hide(w, self.english) {
                return false;
            }
            self.tray_available = false;
        }
        if self.guard_activity(None, w, cx) {
            return false;
        }
        if from_tray || self.options.text("closeAction") == "quit" {
            self.snapshot_tabs(false);
            true
        } else {
            if self
                .modal
                .as_ref()
                .is_none_or(|m| matches!(m.kind, Kind::Settings))
            {
                let parent = self.modal.take();
                self.dialog(Kind::Quit, w, cx);
                self.modal.as_mut().unwrap().return_modal = parent.map(Box::new);
            }
            false
        }
    }

    pub(super) fn offer_tabs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.options.value["lastTabs"]["tabs"]
            .as_array()
            .is_none_or(|tabs| tabs.is_empty())
        {
            return;
        }
        match self.options.text("restoreTabs") {
            "always" => self.restore_tabs(w, cx),
            "never" if self.options.value["lastTabs"]["reopenOnce"] == true => {
                self.restore_tabs(w, cx)
            }
            "never" => {}
            _ => self.dialog(Kind::RestoreTabs, w, cx),
        }
    }

    pub(super) fn restore_tabs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let saved = self.options.value["lastTabs"].take();
        let mut active = None;
        let mode = saved["mode"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| self.options.value["connectionRules"]["startup"].as_str())
            .unwrap_or("quiet")
            .to_owned();
        for (index, item) in saved["tabs"]
            .as_array()
            .into_iter()
            .flatten()
            .take(50)
            .enumerate()
        {
            let target = &item["target"];
            if let Some(id) = target["bucketId"].as_str() {
                if let Some(p) = self.buckets.iter().find(|p| p.id == id).cloned() {
                    let id = self.bucket_tab(p, w, cx);
                    if saved["active"].as_u64() == Some(index as u64) {
                        active = Some(id)
                    }
                }
                continue;
            }
            let remote = item["kind"] == "ssh";
            let server = if remote {
                let Some(server) = target["serverId"]
                    .as_str()
                    .and_then(|id| self.core.store.get(id))
                    .or_else(|| {
                        Destination::parse(target["destination"].as_str()?)
                            .ok()
                            .map(|d| d.to_server())
                    })
                else {
                    continue;
                };
                Some(server)
            } else if target["local"].is_object() {
                None
            } else {
                continue;
            };
            self.seq += 1;
            // Keep restored tabs outside the live SSH session id range until Enter.
            let id = u64::MAX - self.seq as u64;
            if saved["active"].as_u64() == Some(index as u64) {
                active = Some(id)
            }
            self.tabs.push(Tab {
                panel: Default::default(),
                link: connections::Link {
                    queued: !remote || mode != "manual",
                    quiet: remote && mode == "quiet",
                    ..Default::default()
                },
                bucket: None,
                local_shell: None,
                id,
                token: self.seq,
                remote,
                server,
                pending_target: Some(target.clone()),
                title: item["title"].as_str().unwrap_or("Terminal").to_owned(),
                status: SessionStatus::Disconnected,
                term: Arc::new(Mutex::new(Terminal::with_scrollback(
                    30,
                    100,
                    self.scrollback,
                ))),
                log: VecDeque::new(),
                forwards: vec![],
            });
        }
        self.select(active.or_else(|| self.tabs.first().map(|t| t.id)), w, cx);
    }

    pub(super) fn resume_tab(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active {
            self.resume_id(id, false, w, cx);
        }
    }
    pub fn resume_id(
        &mut self,
        id: SessionId,
        background: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<SessionId> {
        let Some(index) = self
            .tabs
            .iter()
            .position(|t| t.id == id && t.pending_target.is_some())
        else {
            return None;
        };
        self.tabs[index].link.queued = false;
        let quiet = background && self.tabs[index].link.quiet;
        let tab = &self.tabs[index];
        let target = tab.pending_target.as_ref().unwrap();
        let shell = target["local"]["profile"].as_str().and_then(|name| {
            if name == "custom" {
                Some(self.shells.len())
            } else {
                self.shells.iter().position(|s| s.id == name)
            }
        });
        let before = self.tabs.len();
        self.hub.background = true;
        let mut target = tab.server.clone();
        if background && let Some(server) = target.as_mut() {
            server.startup_commands = None;
        }
        self.connect(target, shell, w, cx);
        self.hub.background = false;
        if self.tabs.len() == before {
            return None;
        }
        let mut tab = self.tabs.pop().unwrap();
        let live = tab.id;
        tab.server = self.tabs[index].server.clone();
        tab.link.quiet = quiet;
        self.tabs[index] = tab;
        if self.active == Some(id) {
            if background {
                self.active = Some(live);
                self.monitor_active();
            } else {
                self.select(Some(live), w, cx);
            }
        }
        cx.notify();
        Some(live)
    }
}
