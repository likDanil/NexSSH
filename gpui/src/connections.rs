use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Instant;

#[derive(Default)]
pub struct Controls {
    pub exit: String,
    pub allow_ai_start: bool,
    pub color: String,
    pub editing: Policy,
    pub expanded: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    pub mode: u8,
    pub enabled: bool,
    pub retry_start: bool,
    pub startup_minutes: u64,
    pub first: u64,
    pub interval: u64,
    pub limit: u64,
    pub backoff: bool,
    pub notify: bool,
    pub sound: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            mode: 0,
            enabled: true,
            first: 5,
            retry_start: true,
            startup_minutes: 5,
            interval: 10,
            limit: 30,
            backoff: false,
            notify: true,
            sound: false,
        }
    }
}
impl Policy {
    fn delay(&self, attempt: u64) -> Duration {
        let seconds = if attempt == 0 {
            self.first
        } else {
            self.interval.saturating_mul(if self.backoff {
                1 << attempt.saturating_sub(1).min(5)
            } else {
                1
            })
        };
        Duration::from_secs(seconds.clamp(1, 600))
    }
}
pub fn global(v: &Value) -> Policy {
    serde_json::from_value(v["connectionRules"]["global"].clone()).unwrap_or_default()
}
pub fn specific(v: &Value, id: &str) -> Policy {
    serde_json::from_value(v["connectionRules"]["servers"][id].clone())
        .unwrap_or_else(|_| global(v))
}
pub fn policy(v: &Value, t: &Tab) -> Policy {
    let p = t
        .server
        .as_ref()
        .map(|s| specific(v, &s.id))
        .unwrap_or_default();
    match p.mode {
        1 => Policy {
            enabled: false,
            ..p
        },
        2 => p,
        _ => global(v),
    }
}
#[derive(Default)]
pub struct Link {
    pub queued: bool,
    pub quiet: bool,
    pub requires_login: bool,
    pub next: Option<Instant>,
    pub attempts: u64,
    pub lost: bool,
    pub exhausted: bool,
    pub recovered: Option<Instant>,
    pub auto: bool,
    pub cancelled: bool,
    pub had_session: bool,
    pub startup: Option<Instant>,
    pub offline_since: Option<Instant>,
    pub reason: String,
    pub alert: bool,
}
impl Link {
    fn schedule(&mut self, p: &Policy) {
        self.exhausted = self.attempts >= p.limit.clamp(1, 999);
        let at = Instant::now() + p.delay(self.attempts);
        self.exhausted |= self.start_expired(at, p);
        self.next = (!self.exhausted).then_some(at);
    }
    fn start_expired(&self, at: Instant, p: &Policy) -> bool {
        self.startup.is_some_and(|start| {
            !p.retry_start
                || at.saturating_duration_since(start)
                    >= Duration::from_secs(60 * p.startup_minutes.clamp(1, 180))
        })
    }
    fn accelerate(&mut self) {
        if let Some(at) = self.next.as_mut() {
            *at = Instant::now();
        }
    }
    pub fn text(&self, en: bool) -> String {
        if self.queued {
            return if en { "Queued" } else { "В очереди" }.into();
        }
        if self.requires_login {
            return if en {
                "Login required · Enter"
            } else {
                "Требуется вход · Enter"
            }
            .into();
        }
        if let Some(at) = self.next {
            let n = at.saturating_duration_since(Instant::now()).as_secs() + 1;
            return if en {
                format!("Lost connection · retry #{} in {n}s", self.attempts + 1)
            } else {
                format!(
                    "Связь потеряна · попытка №{} через {n} с",
                    self.attempts + 1
                )
            };
        }
        if self.exhausted {
            return if en {
                "Retry limit reached · Enter"
            } else {
                "Попытки исчерпаны · Enter"
            }
            .into();
        }
        if self.auto {
            return if en {
                format!("Reconnecting #{}", self.attempts)
            } else {
                format!("Переподключение №{}", self.attempts)
            };
        }
        if self.recovered.is_some() {
            return if en {
                "Reconnected"
            } else {
                "Связь восстановлена"
            }
            .into();
        }
        if self.lost {
            return if en {
                "Connection lost · Enter"
            } else {
                "Соединение потеряно · Enter"
            }
            .into();
        }
        self.reason.clone()
    }
}
pub fn transition(t: &mut Tab, status: SessionStatus, retryable: bool, p: &Policy) -> bool {
    if !t.remote {
        return false;
    }
    let l = &mut t.link;
    match status {
        SessionStatus::Connected => {
            let restored = l.had_session || l.startup.is_some() && l.attempts > 0;
            *l = Link {
                had_session: true,
                ..Default::default()
            };
            if restored {
                if p.notify {
                    l.recovered = Some(Instant::now());
                    l.alert = true;
                }
                return true;
            }
        }
        SessionStatus::Connecting => {
            l.next = None;
            l.queued = false;
            l.recovered = None;
            l.alert = false;
            l.requires_login = false;
        }
        SessionStatus::Disconnected | SessionStatus::Closed => {
            let eligible = t.status == SessionStatus::Connected
                || l.auto
                || (l.startup.is_some() && p.retry_start);
            if eligible && retryable && !l.cancelled {
                l.offline_since.get_or_insert_with(Instant::now);
            }
            l.lost = retryable && eligible && !l.cancelled && status == SessionStatus::Disconnected;
            l.auto = false;
            l.next = None;
            l.recovered = None;
            if !l.lost || l.startup.is_none() {
                l.quiet = false;
            }
            if l.lost && p.enabled {
                l.schedule(p);
            }
            l.alert = p.notify && l.lost;
            return l.lost && (l.attempts == 0 || l.exhausted);
        }
    }
    false
}
pub fn record(t: &mut Tab, msg: impl AsRef<str>) {
    let now = chrono::Local::now();
    t.log
        .push_back(format!("{}  {}", now.format("%H:%M:%S"), msg.as_ref()));
    while t.log.len() > 500 {
        t.log.pop_front();
    }
}
pub fn log_state(t: &mut Tab, status: SessionStatus, en: bool) {
    let label = match status {
        SessionStatus::Connected if t.link.offline_since.is_some() => {
            let n = t.link.offline_since.unwrap().elapsed().as_secs();
            if en {
                format!("Reconnected · downtime {n}s")
            } else {
                format!("Связь восстановлена · простой {n} с")
            }
        }
        SessionStatus::Connected => if en {
            "Connected"
        } else {
            "Подключено"
        }
        .into(),
        SessionStatus::Disconnected if t.status == SessionStatus::Connected => if en {
            "Connection lost"
        } else {
            "Соединение потеряно"
        }
        .into(),
        SessionStatus::Disconnected => if en {
            "Connection failed"
        } else {
            "Нет подключения"
        }
        .into(),
        SessionStatus::Closed => if en {
            "Disconnected"
        } else {
            "Отключено"
        }
        .into(),
        _ => return,
    };
    record(t, label)
}
impl Client {
    pub fn retry_now(&mut self, id: SessionId, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            t.link.accelerate();
        }
        self.tick_links(w, cx);
        cx.notify()
    }
    pub(crate) fn dot_color(&self, t: &Tab, pulse: bool) -> Rgba {
        let l = &t.link;
        let (mut color, anim) = match t.status {
            SessionStatus::Connected => (self.c("green"), false),
            SessionStatus::Connecting => (rgb(0xe9c951), true),
            _ if l.next.is_some() => (rgb(0xf3923f), true),
            _ if l.lost => (rgb(0xe85a5a), !l.exhausted),
            _ => (self.c("text-3"), false),
        };
        if anim && pulse {
            let x = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64();
            color.a *= 0.68 + 0.32 * (x * 2.6).cos() as f32;
        }
        color
    }
    pub fn cancel_retry(&mut self, id: SessionId) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            if t.link.auto {
                let _ = self.core.sessions.disconnect(id);
            }
            t.link = Link {
                had_session: t.link.had_session,
                cancelled: true,
                ..Default::default()
            };
            self.hub.dirty = true;
        }
    }
    pub fn retry(&mut self, id: SessionId, auto: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if t.pending_target.is_some() {
            self.resume_id(id, auto, w, cx);
            return;
        }
        if !auto {
            t.link = Link {
                had_session: t.link.had_session,
                ..Default::default()
            };
        }
        t.link.next = None;
        t.link.queued = false;
        let result = if let Some(mut profile) = t.server.clone() {
            if auto {
                profile.startup_commands = None;
            }
            self.core.sessions.reconnect_ssh(id, profile)
        } else {
            self.core.sessions.reconnect(id)
        };
        match result {
            Ok(()) => {
                t.status = SessionStatus::Connecting;
                t.link.auto = auto;
                if auto {
                    t.link.attempts += 1;
                    let n = t.link.attempts;
                    record(
                        t,
                        if self.english {
                            format!("Retry #{n}")
                        } else {
                            format!("Попытка №{n}")
                        },
                    );
                }
            }
            Err(e) => {
                t.link.reason = e.to_string();
                self.notice = e.to_string();
            }
        }
        cx.notify()
    }
    pub fn tick_links(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.integration.controller.expire_output();
        let limit = self.options.value["connectionRules"]["parallel"]
            .as_u64()
            .unwrap_or(3)
            .clamp(1, 32) as usize;
        let mut candidates = vec![];
        let mut busy = 0;
        for t in &mut self.tabs {
            if t.status == SessionStatus::Connecting
                && !self.pending.iter().any(|(id, _, _)| *id == t.id)
            {
                busy += 1;
            }
            if t.link.next.is_some() || t.link.recovered.is_some() {
                if t.link
                    .recovered
                    .is_some_and(|at| now.duration_since(at).as_secs() > 12)
                {
                    t.link.recovered = None;
                    t.link.alert = false;
                }
                self.hub.dirty = true;
                cx.notify();
            }
            if !t.remote && t.pending_target.is_some() && self.launch_dirs.is_some() {
                continue;
            }
            if t.link.queued || t.link.next.is_some_and(|at| now >= at) {
                let rule = policy(&self.options.value, t);
                if t.link.next.is_some() && (!rule.enabled || t.link.start_expired(now, &rule)) {
                    t.link.exhausted = rule.enabled;
                    t.link.next = None;
                    continue;
                }
                candidates.push(t.id)
            }
        }
        candidates.sort_by_key(|&id| Some(id) != self.active);
        for id in candidates.into_iter().take(limit.saturating_sub(busy)) {
            self.retry(id, true, w, cx);
        }
    }
    pub fn startup(&self, exit: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut opts = vec![
            (
                "manual".into(),
                self.tr("Вручную по Enter", "Manual · Enter").into(),
            ),
            (
                "quiet".into(),
                self.tr("Без запроса пароля", "Without prompts").into(),
            ),
            ("all".into(), self.tr("Ко всем", "All servers").into()),
        ];
        if exit {
            opts.insert(
                0,
                (
                    "".into(),
                    self.tr("Как в настройках", "Use preferences").into(),
                ),
            );
        }
        self.dropdown(
            "startup-mode",
            if exit {
                &self.links.exit
            } else {
                self.options.value["connectionRules"]["startup"]
                    .as_str()
                    .unwrap_or("quiet")
            },
            202.,
            opts,
            cx,
            move |v, s, _, cx| {
                if exit {
                    v.links.exit = s.into()
                } else {
                    v.options.value["connectionRules"]["startup"] = json!(s);
                    v.save()
                }
                cx.notify()
            },
        )
    }
    fn change_link_rule(&mut self, edit: bool, key: &str, value: Value) {
        let mut p = json!(if edit {
            self.links.editing.clone()
        } else {
            global(&self.options.value)
        });
        p[key] = value;
        if edit {
            self.links.editing = serde_json::from_value(p).unwrap_or_default()
        } else {
            self.options.value["connectionRules"]["global"] = p;
            self.save()
        }
    }
    pub fn link_settings(&self, edit: bool, cx: &mut Context<Self>) -> Div {
        let p = if edit {
            self.links.editing.clone()
        } else {
            global(&self.options.value)
        };
        let mut groups = self.settings_stack();
        let mut b = if edit {
            div().flex().flex_col().flex_shrink_0().w_full().gap_1()
        } else {
            self.settings_card()
        };
        let title = self.tr("Автопереподключение SSH", "SSH auto-reconnect");
        if edit {
            b = b.child(self.btn(
                "connection-expand",
                if self.links.expanded {
                    "chevronDown"
                } else {
                    "chevronRight"
                },
                title,
                cx,
                |v, _, cx| {
                    v.links.expanded = !v.links.expanded;
                    cx.notify()
                },
            ));
            if !self.links.expanded {
                return b;
            }
            let opts = [
                ("Общие настройки", "Global"),
                ("Отключить", "Disabled"),
                ("Индивидуально", "Custom"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (a, b))| (i.to_string(), self.tr(a, b).into()))
            .collect();
            b = b.child(self.setting(
                self.tr("Режим", "Mode"),
                "",
                self.dropdown(
                    "link-mode",
                    &p.mode.to_string(),
                    186.,
                    opts,
                    cx,
                    |v, s, _, cx| {
                        v.links.editing.mode = s.parse().unwrap_or_default();
                        cx.notify()
                    },
                ),
            ));
            if p.mode != 2 {
                return b;
            }
        } else {
            let keep = self.options.value["connectionRules"]["restorePinned"] != false;
            b = b.child(self.setting(
                self.tr(
                    "Восстанавливать закреплённые вкладки",
                    "Restore pinned tabs",
                ),
                self.tr(
                    "Даже если остальные вкладки не восстанавливаются",
                    "Even when other tabs are not restored",
                ),
                self.switch("restore-pins", keep, cx, move |v| {
                    v.options.value["connectionRules"]["restorePinned"] = json!(!keep);
                    v.save()
                }),
            ));
            let n = self.options.value["connectionRules"]["parallel"]
                .as_u64()
                .unwrap_or(3);
            b = b
                .child(self.setting(
                    self.tr("При восстановлении вкладок", "Restored tabs"),
                    self.tr(
                        "Фоновые подключения без смены фокуса",
                        "Background connections keep focus",
                    ),
                    self.startup(false, cx),
                ))
                .child(
                    self.setting(
                        self.tr("Одновременно подключать", "Parallel connections"),
                        "",
                        self.dropdown(
                            "parallel",
                            &n.to_string(),
                            105.,
                            [1, 2, 3, 4, 5, 8, 10, 16, 24, 32]
                                .into_iter()
                                .map(|n| (n.to_string(), n.to_string()))
                                .collect(),
                            cx,
                            |v, s, _, _| {
                                v.options.value["connectionRules"]["parallel"] =
                                    json!(s.parse::<u64>().unwrap_or(3));
                                v.save()
                            },
                        ),
                    ),
                );
        }
        if !edit {
            groups = groups.child(
                self.settings_group(self.tr("Восстановление вкладок", "Tab restoration"), b),
            );
            b = self.settings_card();
        }
        b = b.child(self.setting(
            title,
            if edit {
                ""
            } else {
                self.tr(
                    "Повторять подключение после обрыва связи.",
                    "Reconnect after a connection drops.",
                )
            },
            self.switch("link-enabled", p.enabled, cx, move |v| {
                v.change_link_rule(edit, "enabled", json!(!p.enabled))
            }),
        ));
        if !p.enabled {
            return if edit { b } else { groups.child(b) };
        }
        let number = |key: &'static str, value: u64, cx: &mut Context<Self>| {
            self.dropdown(
                key,
                &value.to_string(),
                105.,
                [1, 2, 3, 5, 10, 15, 20, 30, 45, 60, 90, 120, 180, 300]
                    .into_iter()
                    .filter(|&x| key != "startup_minutes" || x <= 180)
                    .map(|x| (x.to_string(), x.to_string()))
                    .collect(),
                cx,
                move |v, s, _, _| {
                    v.change_link_rule(edit, key, json!(s.parse::<u64>().unwrap_or(5)))
                },
            )
        };
        let mut delays = layout::row()
            .gap(px(14.))
            .py(px(14.))
            .border_b_1()
            .border_color(self.c("border-soft"));
        for (key, ru, en, value) in [
            ("first", "Первая попытка, с", "First delay, s", p.first),
            ("interval", "Интервал, с", "Interval, s", p.interval),
            ("limit", "Число попыток", "Attempts", p.limit),
        ] {
            let control = number(key, value, cx);
            if edit {
                b = b.child(self.setting(self.tr(ru, en), "", control));
            } else {
                delays = delays.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(self.c("text-2"))
                                .child(self.tr(ru, en)),
                        )
                        .child(control.w_full()),
                );
            }
        }
        if !edit {
            b = b.child(delays);
        }
        b = b.child(self.setting(
            self.tr("Повторять подключение при запуске", "Retry on startup"),
            self.tr(
                "Для восстановленных SSH-вкладок при недоступности сети или VPN",
                "Restored SSH tabs while the network or VPN is unavailable",
            ),
            self.switch("startup-retry", p.retry_start, cx, move |v| {
                v.change_link_rule(edit, "retry_start", json!(!p.retry_start))
            }),
        ));
        if p.retry_start {
            b = b.child(self.setting(
                self.tr(
                    "Ожидание сети при запуске, мин",
                    "Startup retry window, min",
                ),
                "",
                number("startup_minutes", p.startup_minutes, cx),
            ));
        }
        for (key, ru, en, val) in [
            (
                "backoff",
                "Увеличивать интервал",
                "Increase retry delay",
                p.backoff,
            ),
            (
                "notify",
                "Уведомлять о разрыве и восстановлении",
                "Notify on loss and recovery",
                p.notify,
            ),
            ("sound", "Звук уведомления", "Notification sound", p.sound),
        ] {
            if !edit && key == "notify" {
                groups = groups.child(b);
                b = self.settings_card();
            }
            b = b.child(self.setting(
                self.tr(ru, en),
                "",
                self.switch(format!("link-{key}"), val, cx, move |v| {
                    v.change_link_rule(edit, key, json!(!val))
                }),
            ));
        }
        if edit {
            b
        } else {
            groups.child(self.settings_group(self.tr("Уведомления", "Notifications"), b))
        }
    }
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn retry_bounds() {
        let p = Policy {
            limit: 2,
            backoff: true,
            ..Default::default()
        };
        let mut l = Link::default();
        l.schedule(&p);
        assert!(l.next.is_some());
        l.attempts = 2;
        l.schedule(&p);
        assert!(l.exhausted && l.next.is_none());
        assert_eq!(p.delay(2).as_secs(), 20);
        assert!(p.delay(999).as_secs() <= 600);
    }
    #[::core::prelude::v1::test]
    fn restore_waits_for_network_but_stops_on_auth_or_deadline() {
        let p = Policy::default();
        let mut t = tab();
        t.status = SessionStatus::Connecting;
        t.link = Link {
            startup: Some(Instant::now()),
            quiet: true,
            ..Default::default()
        };
        assert!(transition(&mut t, SessionStatus::Disconnected, true, &p));
        assert!(t.link.next.is_some() && t.link.quiet);
        t.link.attempts = 1;
        t.link.accelerate();
        assert!(t.link.next.unwrap() <= Instant::now());
        assert_eq!(t.link.attempts, 1);
        t.link.auto = true;
        transition(&mut t, SessionStatus::Disconnected, false, &p);
        assert!(t.link.next.is_none());
        t.link.startup = Some(Instant::now() - Duration::from_secs(301));
        transition(&mut t, SessionStatus::Disconnected, true, &p);
        assert!(t.link.exhausted && t.link.next.is_none());
        let p = Policy {
            retry_start: false,
            ..p
        };
        t.link.startup = Some(Instant::now());
        transition(&mut t, SessionStatus::Disconnected, true, &p);
        assert!(t.link.next.is_none());
    }
    pub(crate) fn tab() -> Tab {
        Tab {
            link: Link {
                had_session: true,
                ..Default::default()
            },
            interactive_agent: false,
            slot: getrandom::u64().expect("tab identifier"),
            pinned: false,
            panel: Default::default(),
            bucket: None,
            local_shell: None,
            pending_target: None,
            server: Some(Server {
                id: "demo".into(),
                ..Default::default()
            }),
            remote: true,
            token: 1,
            id: 1,
            title: "demo".into(),
            term: Arc::new(Mutex::new(Terminal::with_scrollback(20, 80, 1000))),
            status: SessionStatus::Connected,
            log: VecDeque::new(),
            forwards: vec![],
        }
    }
    #[::core::prelude::v1::test]
    fn connection_loss_schedule_recovery_and_cancel() {
        let mut t = tab();
        let p = Policy::default();
        assert!(transition(&mut t, SessionStatus::Disconnected, true, &p,));
        assert!(t.link.alert && t.link.next.is_some());
        t.link.auto = true;
        t.link.attempts = 1;
        t.status = SessionStatus::Connecting;
        assert!(transition(&mut t, SessionStatus::Connected, false, &p,));
        assert!(t.link.next.is_none() && !t.link.auto && t.link.recovered.is_some());
        t.status = SessionStatus::Connected;
        assert!(!transition(&mut t, SessionStatus::Disconnected, false, &p,));
        assert!(!t.link.lost && t.link.next.is_none());
    }
    #[::core::prelude::v1::test]
    fn never_retry_login_failure_or_initial_failed_connection() {
        let mut t = tab();
        t.status = SessionStatus::Connecting;
        for (auto, network) in [(true, false), (false, true)] {
            t.link.auto = auto;
            transition(
                &mut t,
                SessionStatus::Disconnected,
                network,
                &Policy::default(),
            );
            assert!(t.link.next.is_none());
        }
    }
    #[::core::prelude::v1::test]
    fn profile_overrides_are_isolated() {
        let t = tab();
        let v = json!({"connectionRules":{"global":{"first":7},"servers":{"demo":{"mode":1}}}});
        assert!(!policy(&v, &t).enabled);
        assert!(specific(&v, "elsewhere").enabled);
        assert_eq!(specific(&v, "elsewhere").first, 7);
    }
    #[cfg(windows)]
    #[::core::prelude::v1::test]
    fn windows_catalog_has_local_and_s3() {
        let tools = agents::catalog();
        assert_eq!(
            tools
                .iter()
                .filter(|t| t["name"].as_str().unwrap().starts_with("s3_"))
                .count(),
            10
        );
        assert_eq!(tools.len(), 22);
        assert!(tools.iter().any(|t| t["name"] == "server_knowledge"));
        assert!(tools.iter().any(|t| t["name"] == "run_server_tool"));
        assert!(tools.iter().any(|t| t["name"] == "read_command_output"));
        assert!(tools.iter().any(|t| t["name"] == "run_local_command"));
    }
}
