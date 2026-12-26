use super::*;
use dialogs::Kind;
use serde_json::{Value, json};

impl Client {
    pub(super) fn snapshot_tabs(&mut self, remember: bool) {
        let enabled = remember || self.options.text("restoreTabs") == "always";
        self.save_session_list(enabled);
    }

    pub(super) fn save_session_list(&mut self, enabled: bool) {
        let keep_pins = self.options.value["connectionRules"]["restorePinned"] != false;
        let saved = self
            .tabs
            .iter()
            .filter(|t| enabled || (keep_pins && t.pinned))
            .collect::<Vec<_>>();
        self.options.value["lastTabs"] = if !saved.is_empty() {
            let items=saved.iter().map(|t|{
                if let Some(b)=&t.bucket{return json!({"kind":"s3","pinned":t.pinned,"title":t.title,"target":{"bucketId":b.profile.id}})}
                let target=t.pending_target.clone().unwrap_or_else(||match &t.server{
                    Some(s) if !s.id.is_empty()=>json!({"serverId":s.id}),
                    Some(s)=>json!({"destination":s.destination()}),
                    None=>json!({"local":{"profile":self.shells.iter().find(|p|p.name==t.title).map(|p|p.id.as_str()).or(Some("custom"))}})
                });
                json!({"pinned":t.pinned,"kind":if t.remote{"ssh"}else{"local"},"title":t.title,"target":target,"subtitle":""})
            }).collect::<Vec<_>>();
            json!({"tabs":items,"mode":self.links.exit,"reopenOnce":self.options.text("restoreTabs")=="never","active":saved.iter().position(|t|Some(t.id)==self.active)})
        } else {
            Value::Null
        };
        self.save();
    }

    pub(super) fn request_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let from_tray = window_frame::is_hidden(w);
        if !from_tray && self.options.text("closeAction") == "tray" && self.tray_available {
            if window_frame::hide(w, self.english) {
                return false;
            }
            self.tray_available = false;
        }
        if self.guard_activity(None, w, cx) {
            #[cfg(windows)]
            if from_tray {
                window_frame::activate(w, self.tray_available);
            }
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
        let only_pins = self.options.value["lastTabs"]["tabs"]
            .as_array()
            .is_some_and(|items| items.iter().all(|i| i["pinned"] == true));
        if only_pins && self.options.value["connectionRules"]["restorePinned"] != false {
            self.restore_tabs(w, cx);
            return;
        }
        match self.options.text("restoreTabs") {
            "always" => self.restore_tabs(w, cx),
            "never" if self.options.value["lastTabs"]["reopenOnce"] == true => {
                self.restore_tabs(w, cx)
            }
            "never" => self.restore_pinned(w, cx),
            _ => self.dialog(Kind::RestoreTabs, w, cx),
        }
    }

    pub(super) fn restore_pinned(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.options.value["connectionRules"]["restorePinned"] == false {
            return;
        }
        if let Some(items) = self.options.value["lastTabs"]["tabs"].as_array_mut() {
            items.retain(|i| i["pinned"] == true);
            if !items.is_empty() {
                self.restore_tabs(w, cx)
            }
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
                    if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                        t.pinned = item["pinned"] == true;
                    }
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
                interactive_agent: false,
                slot: getrandom::u64().expect("tab identifier"),
                pinned: item["pinned"] == true,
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
        self.tabs.sort_by_key(|t| !t.pinned);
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
        self.resume_target(id, background, background, w, cx)
    }
    pub fn resume_target(
        &mut self,
        id: SessionId,
        background: bool,
        skip_commands: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<SessionId> {
        let index = self
            .tabs
            .iter()
            .position(|t| t.id == id && t.pending_target.is_some())?;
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
        if skip_commands && let Some(server) = target.as_mut() {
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
        if background && tab.remote {
            tab.link.startup = Some(std::time::Instant::now());
        }
        tab.slot = self.tabs[index].slot;
        tab.pinned = self.tabs[index].pinned;
        self.tabs[index] = tab;
        if self.active == Some(id) {
            if background {
                self.active = Some(live);
                self.monitor_active();
            } else {
                self.select(Some(live), w, cx);
            }
        }
        self.sync_tab_view();
        cx.notify();
        Some(live)
    }
}
