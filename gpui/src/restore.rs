use super::*;
use dialogs::Kind;
use serde_json::{Value, json};

fn shell_index(shells: &[ShellProfile], profile: &str) -> Option<usize> {
    match profile {
        "custom" => Some(shells.len()),
        id => shells.iter().position(|s| s.id == id),
    }
}

fn saved_target(tab: &Tab) -> Value {
    if let Some(target) = &tab.pending_target {
        return target.clone();
    }
    if let Some(s) = &tab.server {
        if !s.id.is_empty() {
            return json!({"serverId":s.id});
        }
        return json!({"destination":s.destination()});
    }
    json!({"local":{"profile":tab.local_shell.as_ref().map(|shell| &shell.profile)}})
}

fn keep_pinned(saved: &mut Value) -> bool {
    let active = saved["active"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok());
    let Some(items) = saved["tabs"].as_array_mut() else {
        return false;
    };
    let retained = active
        .filter(|&i| items.get(i).is_some_and(|t| t["pinned"] == true))
        .map(|i| items[..i].iter().filter(|t| t["pinned"] == true).count());
    items.retain(|t| t["pinned"] == true);
    let any = !items.is_empty();
    saved["active"] = json!(retained);
    any
}

impl Client {
    /// An absent profile in older data means the configured default. A missing
    /// named profile must never silently open a different shell.
    pub(super) fn restored_shell(&self, target: &Value) -> Result<Option<usize>, String> {
        let Some(id) = target["local"]["profile"]
            .as_str()
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        shell_index(&self.shells, id)
            .map(Some)
            .ok_or_else(|| format!("{} · {id}", ui("gpui.noShell")))
    }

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
            let items = saved.iter().map(|t| {
                if let Some(b)=&t.bucket {
                    return json!({"kind":"s3","pinned":t.pinned,"title":t.title,"target":{"bucketId":b.profile.id}});
                }
                json!({"pinned":t.pinned,"kind":if t.remote{"ssh"}else{"local"},"title":t.title,"target":saved_target(t),"subtitle":""})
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
        if keep_pinned(&mut self.options.value["lastTabs"]) {
            self.restore_tabs(w, cx)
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
        if !self.tabs[index].remote && self.launch_dirs.is_some() {
            // Profile discovery is asynchronous. Leave this tab in the queue.
            self.tabs[index].link.queued = true;
            return None;
        }
        self.tabs[index].link.queued = false;
        let quiet = background && self.tabs[index].link.quiet;
        let tab = &self.tabs[index];
        let shell = if tab.remote {
            None
        } else {
            match self.restored_shell(tab.pending_target.as_ref()?) {
                Ok(shell) => shell,
                Err(reason) => {
                    self.tabs[index].link.reason = reason.clone();
                    if self.active == Some(id) {
                        self.notice = reason;
                    }
                    cx.notify();
                    return None;
                }
            }
        };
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

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn retained_tabs_keep_the_active_profile() {
        let mut saved =
            json!({"active":2, "tabs":[{"title":"hidden"},{"pinned":true},{"pinned":true}]});
        assert!(keep_pinned(&mut saved));
        assert_eq!(saved["active"], 1);
        assert_eq!(saved["tabs"].as_array().unwrap().len(), 2);
        saved["tabs"][1]["pinned"] = false.into();
        assert!(keep_pinned(&mut saved));
        assert!(saved["active"].is_null());
    }

    #[::core::prelude::v1::test]
    fn saved_target_ignores_titles_and_never_serializes_commands() {
        let mut tab = crate::connections::tests::tab();
        tab.remote = false;
        tab.server = None;
        tab.title = "Renamed title".into();
        tab.local_shell = Some(LocalShell {
            profile: "wsl:Example".into(),
            command: profile("not persisted").command(None),
        });
        assert_eq!(
            saved_target(&tab),
            json!({"local":{"profile":"wsl:Example"}})
        );
        tab.title = "Another title".into();
        tab.local_shell.as_mut().unwrap().profile = "custom".into();
        assert_eq!(saved_target(&tab), json!({"local":{"profile":"custom"}}));
        tab.pending_target = Some(json!({"local":{"profile":"pwsh"}}));
        assert_eq!(saved_target(&tab), json!({"local":{"profile":"pwsh"}}));
    }
    fn profile(id: &str) -> ShellProfile {
        ShellProfile {
            id: id.into(),
            kind: nexssh_core::local::ShellKind::Unix,
            name: "Identical display name".into(),
            program: id.into(),
            args: vec![],
            default: false,
        }
    }
    #[::core::prelude::v1::test]
    fn use_identity_even_with_duplicate_names_and_a_new_order() {
        let mut list = [profile("first"), profile("second")];
        assert_eq!(shell_index(&list, "second"), Some(1));
        list.reverse();
        assert_eq!(shell_index(&list, "second"), Some(0));
        assert_eq!(shell_index(&list, "missing"), None);
        assert_eq!(shell_index(&list, "custom"), Some(2));
    }
}
