use super::detection::{BUILTINS, Config, Rule, Watch};
use super::*;
use crate::{
    EventRow, RuleForm, Signal,
    agents::{self, Activity, ActivityStatus as Status},
};
use nexssh_core::AgentAccess;
use slint::winit_030::{WinitWindowAccessor, winit::window::UserAttentionType};
use std::{collections::HashMap, time::Instant};
fn tr(r: bool, ru: &'static str, en: &'static str) -> &'static str {
    if r { ru } else { en }
}
fn ru(ui: &AppWindow) -> bool {
    ui.global::<crate::I18n>().get_language() == "ru"
}
fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}
fn command(a: &Activity) -> bool {
    matches!(a.tool.as_str(), "run_command" | agents::local::TOOL)
}
fn failed(a: &Activity) -> bool {
    a.status == Status::Failed || a.exit_code.is_some_and(|c| c != 0)
}
fn elapsed(a: &Activity) -> String {
    clock(
        a.duration_ms
            .unwrap_or_else(|| agents::now_ms().saturating_sub(a.started_at.unwrap_or(a.at))),
    )
}
fn caption(a: &Activity, r: bool) -> String {
    let status = match a.status {
        Status::Running => tr(r, "Выполняется", "Running"),
        Status::Waiting => tr(r, "Ожидание", "Waiting"),
        Status::Denied => tr(r, "Отклонено", "Denied"),
        _ if failed(a) => tr(r, "Ошибка", "Failed"),
        _ => tr(r, "Завершено", "Completed"),
    };
    format!("{} · {} · {}", a.agent, status, elapsed(a))
}
fn row(id: &str, title: &str) -> EventRow {
    EventRow {
        id: id.into(),
        title: title.into(),
        ..Default::default()
    }
}
fn section(title: &str) -> EventRow {
    EventRow {
        section: true,
        ..row("", title)
    }
}
fn option(id: &str, title: &str, value: &str) -> EventRow {
    EventRow {
        value: value.into(),
        ..row(id, title)
    }
}
fn switch(id: &str, title: &str, checked: bool) -> EventRow {
    EventRow {
        checked,
        switcher: true,
        ..row(id, title)
    }
}
fn number(s: &str) -> u64 {
    s.split_once(':')
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(u64::MAX)
}

#[derive(Clone)]
struct Pending {
    id: String,
    agent: String,
    job: Option<u64>,
    tab: Option<u64>,
    title: String,
    detail: String,
    expires: Instant,
    deferred: bool,
}
impl Pending {
    fn left(&self) -> u64 {
        self.expires
            .saturating_duration_since(Instant::now())
            .as_secs()
            + 1
    }
}
enum Close {
    Tab(u64),
    Quit(bool, bool),
}
// Only the label and an opaque key are needed for a live permission.
// Neither the key nor command history is exposed to the UI model.
struct Principal {
    id: u64,
    tab: u64,
    key: String,
    agent: String,
    server_id: String,
}
#[derive(Default)]
pub(super) struct Hub {
    config: Config,
    patterns: HashMap<String, regex::Regex>,
    watches: HashMap<u64, Watch>,
    signals: HashMap<u64, Signal>,
    input: Option<Instant>,
    last_scan: Option<Instant>,
    last_sound: Option<Instant>,
    queue: Vec<Pending>,
    showing: String,
    force: String,
    unread: HashSet<u64>,
    seen: HashSet<u64>,
    principals: Vec<Principal>,
    last_clock: u64,
    pub(super) dirty: bool,
    scope: String,
    filter: String,
    edit: String,
    subject: String,
    previous: String,
    closing: Option<Close>,
    pub(super) background: bool,
}
impl Hub {
    pub(super) fn load(s: &Settings) -> Self {
        let config: Config =
            serde_json::from_value(s.value["activityCenter"].clone()).unwrap_or_default();
        Self {
            patterns: config.compile(),
            config,
            ..Default::default()
        }
    }
    fn may_switch(&self, mode: u8) -> bool {
        mode == 2
            || mode == 1
                && self
                    .input
                    .is_none_or(|t| t.elapsed() > Duration::from_secs(3))
    }
    pub(super) fn waiting(&self, id: u64) -> bool {
        self.queue.iter().any(|q| q.job == Some(id))
    }
    pub(super) fn signal(&self, id: u64) -> Signal {
        self.signals.get(&id).cloned().unwrap_or_default()
    }
    pub(super) fn combine(&self, signals: impl Iterator<Item = Signal>) -> Signal {
        let mut s = Signal::default();
        if self.config.sidebar {
            for v in signals {
                s.level = s.level.max(v.level);
                s.key |= v.key;
                s.input |= v.input;
                s.pending += v.pending;
                s.count += v.count;
            }
        }
        s
    }
    fn notify(&mut self, ui: &AppWindow, sound: bool, attention: bool) {
        if attention && !ui.window().is_visible() {
            let _ = ui.show();
            ui.window().set_minimized(true);
        }
        if attention && self.config.flash {
            ui.window().with_winit_window(|w| {
                if !w.has_focus() {
                    w.request_user_attention(Some(UserAttentionType::Informational));
                }
            });
        }
        if sound
            && self
                .last_sound
                .is_none_or(|v| v.elapsed() > Duration::from_millis(1200))
        {
            self.last_sound = Some(Instant::now());
            #[cfg(windows)]
            {
                #[link(name = "user32")]
                unsafe extern "system" {
                    fn MessageBeep(kind: u32) -> i32;
                }
                unsafe {
                    MessageBeep(0x40);
                }
            }
        }
    }
}
impl App {
    pub(super) fn user_input(&mut self) {
        self.hub.input = Some(Instant::now());
        if let Some(t) = self.active.and_then(|i| self.tabs.get(i)) {
            let w = self.hub.watches.entry(t.id).or_default();
            self.hub.dirty |= w.hit.is_some();
            w.input(&t.terminal.lock().unwrap());
        }
    }
    pub(super) fn background_open(&self, ui: &AppWindow) -> bool {
        self.dialog.is_some()
            || ui.get_overlay() != ""
            || ui.get_hub_page() != ""
            || self.active.is_some() && !self.hub.may_switch(self.hub.config.ai_focus)
    }
    fn poll_terminal(&mut self, ui: &AppWindow, now: Instant) {
        let h = &mut self.hub;
        if !h.config.enabled
            || h.last_scan
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(125))
        {
            return;
        }
        h.last_scan = Some(now);
        let mut go = None;
        for (i, t) in self.tabs.iter().enumerate() {
            if t.status != SessionStatus::Connected {
                h.dirty |= h.watches.remove(&t.id).is_some();
                continue;
            }
            let Ok(mut term) = t.terminal.try_lock() else {
                continue;
            };
            let w = h.watches.entry(t.id).or_default();
            let had = w.hit.is_some();
            let new = w.scan(
                &mut term,
                &h.config,
                &h.patterns,
                t.server_id.as_deref().unwrap_or(""),
                ru(ui),
                now,
            );
            h.dirty |= new || had != w.hit.is_some();
            if new {
                go.get_or_insert(i);
            }
        }
        if let Some(i) = go {
            h.notify(ui, h.config.term_sound, true);
            if h.may_switch(h.config.term_focus)
                && self.dialog.is_none()
                && h.queue.is_empty()
                && ui.get_overlay() == ""
                && ui.get_hub_page() == ""
                && !ui.get_find_open()
            {
                self.select(ui, i);
            }
        }
    }
    pub(super) fn queue_requests(&mut self, ui: &AppWindow) {
        let h = &mut self.hub;
        let old = h.queue.len();
        h.queue.retain(|q| {
            if q.id.starts_with("ask:") {
                self.agents
                    .status
                    .requests
                    .iter()
                    .any(|a| a.id == number(&q.id))
            } else {
                self.tabs.iter().any(|t| {
                    Some(t.id) == q.tab && t.prompts.iter().any(|(id, _)| *id == number(&q.id))
                })
            }
        });
        h.dirty |= old != h.queue.len();
        let before = h.queue.len();
        let deferred = !h.may_switch(h.config.ai_focus);
        for req in &self.agents.status.requests {
            if h.queue
                .iter()
                .any(|q| q.id.starts_with("ask:") && number(&q.id) == req.id)
            {
                continue;
            }
            let tab = req.tab.or_else(|| {
                self.tabs
                    .iter()
                    .find(|t| t.server_id.as_deref() == Some(&req.server_id))
                    .map(|t| t.id)
            });
            h.queue.push(Pending {
                id: format!("ask:{}", req.id),
                agent: req.agent.clone(),
                job: None,
                tab,
                title: req.server_name.clone(),
                detail: format!(
                    "{} · {} · {}",
                    req.agent,
                    req.tool,
                    req.detail.lines().next().unwrap_or("")
                ),
                expires: req.expires,
                deferred,
            });
        }
        for t in &self.tabs {
            for (id, p) in &t.prompts {
                if let Prompt::Sudo { agent, command, .. } = p {
                    if h.queue
                        .iter()
                        .any(|q| q.id.starts_with("sudo:") && number(&q.id) == *id)
                    {
                        continue;
                    }
                    h.queue.push(Pending {
                        id: format!("sudo:{id}"),
                        agent: agent.clone(),
                        job: None,
                        tab: Some(t.id),
                        title: t.title.clone(),
                        detail: format!("{agent} · {command}"),
                        expires: Instant::now() + Duration::from_secs(300),
                        deferred,
                    });
                }
            }
        }
        // Bind the display to the oldest matching running command. All decisions
        // still go through the unique prompt id, never the displayed name or text.
        for q in &mut h.queue {
            if q.job.is_none() && q.id.starts_with("sudo:") {
                q.job = self
                    .agents
                    .status
                    .activity
                    .iter()
                    .rev()
                    .find(|a| {
                        a.status == Status::Running
                            && a.session_id == q.tab
                            && a.agent == q.agent
                            && a.tool == "run_command"
                            && (a.detail.starts_with("sudo ")
                                || a.detail.starts_with("/usr/bin/sudo "))
                    })
                    .map(|a| a.id);
            }
        }
        if old != h.queue.len() {
            self.tabs_dirty = true;
        }
        if h.queue.is_empty()
            && ui.get_notice()
                == tr(
                    ru(ui),
                    "ИИ ожидает подтверждения. Откройте колокольчик.",
                    "AI needs approval. Open the notification bell.",
                )
        {
            ui.set_notice("".into());
        }
        if h.queue.len() > before {
            h.dirty = true;
            h.notify(ui, h.config.ai_sound, true);
            if deferred && self.dialog.is_none() {
                ui.set_notice(
                    tr(
                        ru(ui),
                        "ИИ ожидает подтверждения. Откройте колокольчик.",
                        "AI needs approval. Open the notification bell.",
                    )
                    .into(),
                );
            }
        }
        if !h.showing.is_empty()
            && (!h.queue.iter().any(|q| q.id == h.showing) || self.dialog.is_none())
        {
            h.showing.clear();
            ui.set_queue_time("".into());
            h.dirty = true;
        }
        if self.dialog.is_none()
            && ui.get_overlay() == ""
            && ui.get_hub_page() == ""
            && !ui.get_find_open()
        {
            let forced = !h.force.is_empty();
            let next = if forced {
                h.queue.iter().find(|q| q.id == h.force)
            } else {
                h.queue.iter().find(|q| !q.deferred)
            };
            if let Some(q) = next.cloned()
                && (forced || !deferred)
            {
                h.force.clear();
                if let Some(i) = self.tabs.iter().position(|t| Some(t.id) == q.tab)
                    && self.active != Some(i)
                {
                    self.select(ui, i);
                }
                if q.id.starts_with("ask:") {
                    if let Some(req) = self
                        .agents
                        .status
                        .requests
                        .iter()
                        .find(|a| a.id == number(&q.id))
                        .cloned()
                    {
                        self.show_agent_request(ui, &req);
                    }
                } else if let Some(t) = self.active()
                    && let Some((id, p @ Prompt::Sudo { .. })) =
                        t.prompts.iter().find(|(id, _)| *id == number(&q.id))
                {
                    prompts::show(ui, p);
                    self.dialog = Some(Dialog::Auth {
                        token: t.token,
                        id: *id,
                    });
                }
                if self.dialog.is_some() {
                    self.hub.showing = q.id;
                }
            } else if forced {
                h.force.clear();
            }
        }
        if !self.hub.showing.is_empty()
            && let Some(i) = self.hub.queue.iter().position(|q| q.id == self.hub.showing)
        {
            let left = self.hub.queue[i].left();
            let label = format!(
                "{}/{}  ·  {:02}:{:02}",
                i + 1,
                self.hub.queue.len(),
                left / 60,
                left % 60
            );
            if ui.get_queue_time() != label.as_str() {
                ui.set_queue_time(label.into());
                ui.set_queue_urgent(left <= 15);
            }
        }
    }
    fn activity_state(&mut self, ui: &AppWindow) {
        let h = &mut self.hub;
        let r = ru(ui);
        let mut signals = HashMap::new();
        let mut header = String::new();
        let mut stop = String::new();
        let mut beep = false;
        let list = &self.agents.status.activity;
        h.seen.retain(|id| list.iter().any(|a| a.id == *id));
        h.unread.retain(|id| h.seen.contains(id));
        h.watches
            .retain(|id, _| self.tabs.iter().any(|t| t.id == *id));
        let reading = ui.window().is_visible()
            && !ui.window().is_minimized()
            && ui.get_reading_output()
            && ui.get_overlay() == ""
            && ui.get_hub_page() == ""
            && self.dialog.is_none();
        let mut count = h.queue.len() as i32;
        let ctl = &self.agents.controller;
        h.principals.retain(|p| {
            self.tabs.iter().any(|t| t.id == p.tab)
                && (list.iter().any(|a| a.id == p.id)
                    || ctl.grants(p.tab, &p.server_id, &p.key) != (false, false)
                    || self.core.sessions.has_sudo_for(p.tab, &p.key)
                    || ctl.local.granted(p.tab, &p.key))
        });
        for a in list {
            if let Some(tab) = a.session_id
                && self.tabs.iter().any(|t| t.id == tab)
                && let Some(key) = ctl.owner(a.id)
                && !h.principals.iter().any(|p| p.tab == tab && p.key == key)
            {
                h.principals.push(Principal {
                    id: a.id,
                    tab,
                    key,
                    agent: a.agent.clone(),
                    server_id: a.server_id.clone(),
                });
            }
        }
        for (i, t) in self.tabs.iter().enumerate() {
            let mut s = Signal::default();
            let mut names = HashSet::new();
            let mut tips = vec![];
            let mut running = 0;
            let mut latest = None;
            let mut current = None;
            for a in list
                .iter()
                .filter(|a| a.session_id == Some(t.id) && command(a))
            {
                latest.get_or_insert(a);
                let key = self
                    .agents
                    .controller
                    .owner(a.id)
                    .unwrap_or_else(|| a.agent.clone());
                if a.status == Status::Running && h.waiting(a.id) {
                    continue;
                }
                if a.status == Status::Running {
                    running += 1;
                    current.get_or_insert(a);
                    s.level = s.level.max(3);
                } else if matches!(a.status, Status::Done | Status::Failed) {
                    if h.seen.insert(a.id) {
                        h.unread.insert(a.id);
                        beep |= if failed(a) {
                            h.config.error_sound
                        } else {
                            h.config.done_sound
                        };
                    }
                    if self.active == Some(i) && reading {
                        h.unread.remove(&a.id);
                    }
                    if h.unread.contains(&a.id) {
                        s.level = s.level.max(if failed(a) { 4 } else { 2 });
                    }
                }
                if names.insert(key) {
                    tips.push(format!(
                        "{}\n{}",
                        caption(a, r),
                        a.detail
                            .lines()
                            .next()
                            .unwrap_or("")
                            .chars()
                            .take(92)
                            .collect::<String>()
                    ));
                }
                s.level = s.level.max(1);
            }
            if self.active == Some(i)
                && let Some(a) = current.or(latest)
            {
                header = caption(a, r);
                if running > 0 {
                    stop = if running == 1 {
                        format!("job:{}", a.id)
                    } else {
                        "list".into()
                    };
                }
            }
            for p in h.principals.iter().filter(|p| p.tab == t.id) {
                if names.insert(p.key.clone()) {
                    s.level = s.level.max(1);
                    tips.push(format!(
                        "{} · {}",
                        p.agent,
                        tr(r, "Нет активных команд", "No active commands")
                    ));
                }
            }
            if t.local
                && ctl.local.scope().tab == Some(t.id)
                && ctl.local.scope().mode == AgentAccess::Allow
            {
                s.level = s.level.max(1);
                tips.push(
                    tr(
                        r,
                        "Полный доступ до закрытия вкладки",
                        "Full access until this tab closes",
                    )
                    .into(),
                );
            }

            for q in h.queue.iter().filter(|q| q.tab == Some(t.id)) {
                s.level = 5;
                s.pending += 1;
                if self.active == Some(i) && s.pending == 1 {
                    header = format!(
                        "{} · {} · {}",
                        q.agent,
                        tr(r, "Ожидает подтверждения", "Waiting for approval"),
                        clock(q.left() * 1000)
                    );
                }
                tips.insert(
                    0,
                    format!(
                        "{} · {}",
                        tr(r, "Подтверждение", "Approval"),
                        q.detail.chars().take(86).collect::<String>()
                    ),
                );
            }
            let pending_only: HashSet<_> = h
                .queue
                .iter()
                .filter(|q| {
                    q.tab == Some(t.id)
                        && !h
                            .principals
                            .iter()
                            .any(|p| p.tab == t.id && p.agent == q.agent)
                })
                .map(|q| &q.agent)
                .collect();
            s.count = (names.len() + pending_only.len()) as i32;
            if let Some(hit) = h.watches.get(&t.id).and_then(|w| w.hit.as_ref()) {
                s.input = true;
                count += 1;
                tips.push(hit.name.clone());
            }
            if t.prompts
                .front()
                .is_some_and(|(_, p)| !matches!(p, Prompt::Sudo { .. }))
            {
                s.input = true;
                count += 1;
            }
            s.key = self.core.sessions.sudo_active(t.id);
            if s.key {
                s.level = s.level.max(1);
            }
            s.tip = tips.join("\n").into();
            if !h.config.badges {
                s.level = 0;
            }
            signals.insert(t.id, s);
        }
        if beep {
            h.notify(ui, true, false);
        }
        if h.signals != signals {
            let visual = signals.iter().any(|(id, s)| {
                h.signals.get(id).is_none_or(|old| {
                    (old.level, old.key, old.input, old.pending, old.count)
                        != (s.level, s.key, s.input, s.pending, s.count)
                })
            });
            if visual {
                self.tabs_dirty = true;
            } else if let Some(model) = ui.get_tabs().as_any().downcast_ref::<VecModel<TabRow>>() {
                for (i, t) in self.tabs.iter().enumerate() {
                    if let Some(mut tab) = model.row_data(i)
                        && tab.signal.tip != signals[&t.id].tip
                    {
                        tab.signal.tip = signals[&t.id].tip.clone();
                        model.set_row_data(i, tab);
                    }
                }
            }
            h.signals = signals;
        }
        if ui.get_waiting_count() != count {
            ui.set_waiting_count(count);
        }
        if ui.get_ai_summary() != header.as_str() {
            ui.set_ai_summary(header.into());
        }
        if ui.get_ai_stop() != stop.as_str() {
            ui.set_ai_stop(stop.into());
        }
    }
    pub(super) fn activity_tick(&mut self, ui: &AppWindow, changed: bool) {
        self.poll_terminal(ui, Instant::now());
        self.queue_requests(ui);
        let second = agents::now_ms() / 1000;
        if changed || self.tabs_dirty || self.hub.dirty || self.hub.last_clock != second {
            self.hub.last_clock = second;
            self.hub.dirty = false;
            self.activity_state(ui);
            if ui.get_hub_page() == "center" {
                self.render_hub(ui, "center");
            }
        }
    }
    fn render_hub(&self, ui: &AppWindow, page: &str) {
        let h = &self.hub;
        let r = ru(ui);
        let id = number(&h.subject);
        let tab = self.tabs.iter().find(|t| t.id == id);
        let name = tab.map_or("", |t| t.title.as_str());
        let mut rows = Vec::new();
        let title = match page {
            "center" => {
                if ui.get_waiting_count() > 0 {
                    rows.push(section(tr(r, "Требуют внимания", "Needs attention")));
                }
                for q in &h.queue {
                    rows.push(EventRow {
                        level: 5,
                        detail: q.detail.as_str().into(),
                        ..option(&q.id, &q.title, &clock(q.left() * 1000))
                    });
                }
                for t in &self.tabs {
                    if let Some(hit) = h.watches.get(&t.id).and_then(|w| w.hit.as_ref()) {
                        rows.push(EventRow {
                            more: true,
                            level: 5,
                            detail: hit.name.as_str().into(),
                            ..row(&format!("term:{}", t.id), &t.title)
                        });
                    }
                    if t.prompts
                        .front()
                        .is_some_and(|(_, p)| !matches!(p, Prompt::Sudo { .. }))
                    {
                        rows.push(EventRow {
                            level: 5,
                            detail: tr(
                                r,
                                "Подключение требует подтверждения",
                                "Connection needs confirmation",
                            )
                            .into(),
                            ..row(&format!("term:{}", t.id), &t.title)
                        });
                    }
                }
                for running in [true, false] {
                    let mut first = true;
                    for a in self.agents.status.activity.iter().filter(|a| {
                        command(a)
                            && if running {
                                a.status == Status::Running
                            } else {
                                h.unread.contains(&a.id)
                            }
                    }) {
                        let Some(t) = self.tabs.iter().find(|t| Some(t.id) == a.session_id) else {
                            continue;
                        };
                        if running && h.waiting(a.id) {
                            continue;
                        }
                        if first {
                            rows.push(section(if running {
                                tr(r, "Выполняются", "Running")
                            } else {
                                tr(r, "Новые результаты", "New results")
                            }));
                            first = false;
                        }
                        rows.push(EventRow {
                            level: if running {
                                3
                            } else if failed(a) {
                                4
                            } else {
                                2
                            },
                            more: true,
                            stop: running,
                            detail: format!(
                                "{} · {}",
                                a.agent,
                                a.detail.lines().next().unwrap_or("")
                            )
                            .into(),
                            ..option(&format!("job:{}", a.id), &t.title, &elapsed(a))
                        });
                    }
                }
                if rows.is_empty() {
                    rows.push(section(tr(r, "Новых событий нет", "No new events")));
                }
                tr(r, "Активность", "Activity")
            }
            "actions" if h.subject.starts_with("term:") => {
                rows.push(row(
                    &h.subject,
                    tr(r, "Перейти к терминалу", "Go to terminal"),
                ));
                rows.push(row(
                    "hide",
                    tr(r, "Скрыть уведомление", "Dismiss notification"),
                ));
                rows.push(row(
                    "mute",
                    tr(
                        r,
                        "Игнорировать до закрытия вкладки",
                        "Mute until tab closes",
                    ),
                ));
                if tab.is_some_and(|t| t.server_id.is_some()) {
                    rows.push(row(
                        "exclude",
                        tr(
                            r,
                            "Отключить шаблон для сервера",
                            "Disable rule for this server",
                        ),
                    ));
                }
                rows.push(row(
                    "exclude-all",
                    tr(r, "Отключить шаблон для всех", "Disable rule everywhere"),
                ));
                rows.push(row("configure", tr(r, "Настроить шаблоны", "Manage rules")));
                name
            }
            "actions" if h.subject.starts_with("rule:") => {
                rows.push(row(
                    "copy",
                    tr(r, "Копировать в пользовательские", "Copy to custom rules"),
                ));
                if h.config
                    .profile(&h.scope)
                    .rules
                    .iter()
                    .any(|v| v.id == h.subject.trim_start_matches("rule:"))
                {
                    rows.push(row("edit", tr(r, "Изменить", "Edit")));
                    rows.push(row("delete", tr(r, "Удалить", "Delete")));
                }
                tr(r, "Шаблон", "Rule")
            }
            "actions" => {
                let ctl = &self.agents.controller;
                let local = tab.is_some_and(|t| t.local);
                rows.push(row(
                    &format!("view:{id}"),
                    tr(r, "Показать команды ИИ", "Show AI commands"),
                ));
                if local
                    && ctl.local.scope().tab == Some(id)
                    && ctl.local.scope().mode == AgentAccess::Allow
                {
                    rows.push(row(
                        &format!("local-all:{id}"),
                        tr(
                            r,
                            "Отозвать полный доступ к вкладке",
                            "Revoke full access to tab",
                        ),
                    ));
                }

                let mut sudo = false;
                for a in self
                    .agents
                    .status
                    .activity
                    .iter()
                    .filter(|a| a.session_id == Some(id))
                {
                    if command(a) && a.status == Status::Running {
                        rows.push(row(
                            &format!("stop:{}", a.id),
                            &format!(
                                "{} · {} {}",
                                a.agent,
                                tr(r, "Остановить", "Stop"),
                                a.detail.lines().next().unwrap_or("")
                            ),
                        ));
                    }
                }
                for a in h.principals.iter().filter(|p| p.tab == id) {
                    let key = a.key.as_str();
                    let (access, interactive) = ctl.grants(id, &a.server_id, key);
                    let can_sudo = self.core.sessions.has_sudo_for(id, key);
                    sudo |= can_sudo;
                    for (allowed, op, label) in [
                        (can_sudo, "sudo-off", tr(r, "Отозвать sudo", "Revoke sudo")),
                        (
                            interactive,
                            "pty-off",
                            tr(r, "Отозвать интерактивный SSH", "Revoke interactive SSH"),
                        ),
                        (
                            access,
                            "ssh-off",
                            tr(r, "Отозвать доступ SSH", "Revoke SSH access"),
                        ),
                        (
                            local && ctl.local.granted(id, key),
                            "local-off",
                            tr(r, "Отозвать локальный доступ", "Revoke local access"),
                        ),
                    ] {
                        if allowed {
                            rows.push(row(
                                &format!("{op}:{}", a.id),
                                &format!("{} · {}", a.agent, label),
                            ));
                        }
                    }
                }
                if !sudo && self.core.sessions.sudo_active(id) {
                    rows.push(row(
                        &format!("sudo-all:{id}"),
                        tr(r, "Отозвать sudo", "Revoke sudo"),
                    ));
                }
                name
            }
            "pick" => {
                for (i, t) in self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.server_id.as_deref() == Some(h.scope.as_str()))
                {
                    rows.push(EventRow {
                        detail: h.signal(t.id).tip,
                        ..row(
                            &format!("pick:{}", t.id),
                            &format!("{} · {}", i + 1, t.title),
                        )
                    });
                }
                tr(r, "Выберите вкладку", "Select tab")
            }
            "close" => {
                for a in self
                    .agents
                    .status
                    .activity
                    .iter()
                    .filter(|a| command(a) && a.status == Status::Running)
                {
                    if let Some(t) = self.tabs.iter().find(|t| {
                        Some(t.id) == a.session_id
                            && !matches!(h.closing,Some(Close::Tab(token)) if t.token!=token)
                    }) {
                        rows.push(EventRow {
                            section: true,
                            detail: a.detail.as_str().into(),
                            ..option("", &format!("{} · {}", t.title, a.agent), &elapsed(a))
                        });
                    }
                }
                if matches!(h.closing, Some(Close::Tab(_))) {
                    tr(
                        r,
                        "Закрыть вкладку с активной командой ИИ?",
                        "Close tab with a running AI command?",
                    )
                } else {
                    tr(
                        r,
                        "Выйти из NexSSH во время работы ИИ?",
                        "Quit NexSSH while AI is working?",
                    )
                }
            }
            "edit" => tr(r, "Шаблон уведомления", "Notification rule"),
            "rules" => {
                let c = &h.config;
                let mut add = |id: &str, title: &str, pattern: &str| {
                    if !format!("{title} {pattern}")
                        .to_lowercase()
                        .contains(&h.filter)
                    {
                        return;
                    }
                    rows.push(EventRow {
                        more: id != "bel",
                        detail: pattern.into(),
                        section: !h.scope.is_empty() && c.global.disabled.contains(id),
                        ..switch(&format!("rule:{id}"), title, !c.excluded(&h.scope, id))
                    });
                };
                for &(id, ru, en, re) in BUILTINS {
                    add(id, tr(r, ru, en), re);
                }
                for v in c.custom_rules(&h.scope) {
                    add(&v.id, &v.name, &v.pattern);
                }
                tr(r, "Шаблоны и исключения", "Rules and exclusions")
            }
            _ if !h.scope.is_empty() => {
                let mode = h.config.profiles.get(&h.scope).map_or(0, |p| p.mode);
                for (i, title) in [
                    tr(
                        r,
                        "Использовать глобальные настройки",
                        "Use global settings",
                    ),
                    tr(r, "Отключить для этого сервера", "Disable for this server"),
                    tr(r, "Индивидуальные настройки", "Custom settings"),
                ]
                .iter()
                .enumerate()
                {
                    rows.push(option(
                        &format!("mode:{i}"),
                        title,
                        if i == mode as usize { "✓" } else { "" },
                    ));
                }
                if mode == 2 {
                    rows.push(row(
                        "rules",
                        tr(
                            r,
                            "Настроить шаблоны и исключения",
                            "Manage rules and exclusions",
                        ),
                    ));
                }
                tr(r, "Распознавание запросов", "Prompt recognition")
            }
            _ => {
                let c = &h.config;
                let focus = |v| match v {
                    2 => tr(r, "Всегда переходить", "Always switch"),
                    1 => tr(r, "Если не печатаю", "Unless typing"),
                    _ => tr(r, "Только уведомлять", "Notify only"),
                };
                macro_rules! flag {
                    ($key:ident,$ru:literal,$en:literal) => {
                        rows.push(switch(stringify!($key), tr(r, $ru, $en), c.$key))
                    };
                }
                rows.push(section(tr(r, "ИИ-агенты", "AI agents")));
                rows.push(option(
                    "ai_focus",
                    tr(r, "Запросы подтверждения", "Approval requests"),
                    focus(c.ai_focus),
                ));
                flag!(badges, "Значки ИИ на вкладках", "AI badges on tabs");
                flag!(
                    sidebar,
                    "Индикаторы в списке серверов",
                    "Indicators in server list"
                );
                rows.push(section(tr(r, "Терминал пользователя", "User terminal")));
                flag!(
                    enabled,
                    "Распознавать запросы ввода",
                    "Detect input prompts"
                );
                if c.enabled {
                    rows.push(option(
                        "term_focus",
                        tr(r, "Запросы ввода", "Input prompts"),
                        focus(c.term_focus),
                    ));
                    flag!(builtin, "Встроенные шаблоны", "Built-in rules");
                    flag!(custom, "Пользовательские шаблоны", "Custom rules");
                    flag!(dialogs, "Экранные диалоги", "On-screen dialogs");
                    flag!(bell, "Сигнал BEL", "Terminal bell");
                    rows.push(option(
                        "delay",
                        tr(r, "Пауза в выводе", "Output pause"),
                        &format!("{} {}", c.delay, tr(r, "мс", "ms")),
                    ));
                    rows.push(row(
                        "rules",
                        tr(r, "Шаблоны и исключения", "Rules and exclusions"),
                    ));
                }
                rows.push(section(tr(
                    r,
                    "Оповещения Windows",
                    "Windows notifications",
                )));
                flag!(flash, "Подсветка на панели задач", "Flash taskbar icon");
                flag!(ai_sound, "Звук при запросе ИИ", "AI request sound");
                flag!(
                    term_sound,
                    "Звук при запросе терминала",
                    "Terminal prompt sound"
                );
                flag!(done_sound, "Звук завершения команды", "Completion sound");
                flag!(error_sound, "Звук ошибки команды", "Error sound");
                tr(r, "Уведомления", "Notifications")
            }
        };
        let mut title = title.to_string();
        if matches!(page, "settings" | "rules" | "edit")
            && !h.scope.is_empty()
            && let Some(s) = self.core.store.get(&h.scope)
        {
            title += &format!(" · {}", s.name);
        }
        ui.set_hub_title(title.into());
        let current = ui.get_hub_rows();
        // Preserve the pressed row as countdowns tick. Replace the model if
        // identities changed so that a click cannot confirm a different request.
        if current.row_count() == rows.len()
            && let Some(model) = current.as_any().downcast_ref::<VecModel<EventRow>>()
            && current
                .iter()
                .zip(&rows)
                .all(|(a, b)| a.id == b.id && a.title == b.title)
        {
            for (index, row) in rows.into_iter().enumerate() {
                if model.row_data(index).as_ref() != Some(&row) {
                    model.set_row_data(index, row);
                }
            }
        } else {
            ui.set_hub_rows(ModelRc::new(VecModel::from(rows)));
        }
        ui.set_hub_page(page.into());
    }
    fn save_config(&mut self, ui: &AppWindow) {
        self.settings.set_value(
            "activityCenter",
            serde_json::to_value(&self.hub.config).unwrap(),
        );
        self.hub.patterns = self.hub.config.compile();
        for t in &self.tabs {
            if let Some(w) = self.hub.watches.get_mut(&t.id) {
                if !self.hub.config.enabled
                    || self
                        .hub
                        .config
                        .profile(t.server_id.as_deref().unwrap_or(""))
                        .mode
                        == 1
                {
                    w.input(&t.terminal.lock().unwrap());
                } else {
                    w.rescan();
                }
            }
        }
        self.tabs_dirty = true;
        self.hub.dirty = true;
        report(ui, self.settings.flush());
    }
    fn close_hub(&mut self, ui: &AppWindow) {
        self.hub.closing = None;
        ui.set_hub_page("".into());
        ui.set_hub_message("".into());
        ui.set_hub_rows(ModelRc::default());
        ui.set_hub_form(RuleForm::default());
        if ui.get_overlay() == "" && self.dialog.is_none() {
            ui.invoke_focus_terminal();
        }
    }
    pub(super) fn guard_close(
        &mut self,
        ui: &AppWindow,
        token: Option<u64>,
        remember: bool,
        reopen: bool,
    ) -> bool {
        if !self.agents.status.activity.iter().any(|a| {
            command(a)
                && a.status == Status::Running
                && self
                    .tabs
                    .iter()
                    .any(|t| Some(t.id) == a.session_id && token.is_none_or(|v| t.token == v))
        }) {
            return false;
        }
        self.hub.closing = Some(token.map_or(Close::Quit(remember, reopen), Close::Tab));
        ui.set_hub_message(
            tr(
                ru(ui),
                "Получение вывода прервётся. Удалённый процесс может продолжить работу.",
                "Output will stop. The remote process may continue running.",
            )
            .into(),
        );
        self.render_hub(ui, "close");
        true
    }

    fn open_badge(&mut self, ui: &AppWindow, id: u64) {
        if let Some(q) = self.hub.queue.iter().find(|q| q.tab == Some(id)) {
            self.hub.force = q.id.clone();
        }
        self.go_to(ui, id, true)
    }
    fn go_to(&mut self, ui: &AppWindow, id: u64, ai: bool) {
        self.close_hub(ui);
        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            self.select(ui, i);
            if ai {
                self.set_agent_commands_hidden(ui, false);
                self.refresh_agent_commands(ui);
                ui.invoke_show_agent_output();
            }
            ui.invoke_focus_terminal();
        }
    }

    fn change_rule(&mut self, ui: &AppWindow, op: &str) {
        let f = ui.get_hub_form();
        let r = ru(ui);
        let h = &mut self.hub;
        let mut rule = Rule {
            id: h.edit.clone(),
            name: f.name.trim().into(),
            pattern: f.pattern.to_string(),
            kind: f.kind as u8,
            case: f.sensitive,
            screen: f.whole,
        };
        if rule.pattern.trim().is_empty() || rule.pattern.len() > 1024 || rule.name.len() > 128 {
            ui.set_hub_message(
                tr(
                    r,
                    "Введите шаблон до 1024 байт и короткое название.",
                    "Enter a pattern up to 1024 bytes and a short name.",
                )
                .into(),
            );
            return;
        }
        let Ok(re) = rule.compile() else {
            ui.set_hub_message(
                tr(
                    r,
                    "Проверьте выражение. Пустые совпадения запрещены.",
                    "Invalid expression or empty match.",
                )
                .into(),
            );
            return;
        };
        if op == "test" {
            ui.set_hub_message(
                if re.is_match(&f.sample) {
                    tr(r, "Совпадение", "Match")
                } else {
                    tr(r, "Нет совпадения", "No match")
                }
                .into(),
            );
            return;
        }
        if rule.name.is_empty() {
            ui.set_hub_message(tr(r, "Введите название", "Enter a name").into());
            return;
        }
        let profile = h.config.edit(&h.scope);
        if rule.id.is_empty() {
            rule.id = format!("user-{}", agents::now_ms());
            profile.rules.push(rule);
        } else if let Some(old) = profile.rules.iter_mut().find(|v| v.id == rule.id) {
            *old = rule;
        }
        self.save_config(ui);
        self.render_hub(ui, "rules");
    }

    pub(super) fn hub_action(&mut self, ui: &AppWindow, op: &str, value: &str) {
        let r = ru(ui);
        let page = ui.get_hub_page();
        let h = &mut self.hub;
        ui.set_hub_message("".into());
        let id = number(value);
        let subject = number(&h.subject);
        match op {
            "later" => {
                if let Some(i) = h.queue.iter().position(|q| q.id == h.showing) {
                    let mut q = h.queue.remove(i);
                    q.deferred = true;
                    h.queue.push(q);
                    self.dialog = None;
                    prompts::clear(ui);
                    h.showing.clear();
                    ui.invoke_focus_terminal();
                }
                return;
            }
            "center" if self.dialog.is_none() => {
                h.scope.clear();
                h.previous.clear();
                self.render_hub(ui, "center");
                return;
            }
            "settings" => {
                h.previous = page.to_string();
                h.scope = value.into();
                self.render_hub(ui, "settings");
                return;
            }
            "dismiss" => return self.close_hub(ui),
            "back" => {
                let dest = match page.as_str() {
                    "edit" => "rules",
                    "rules" => "settings",
                    "actions" if h.subject.starts_with("rule:") => "rules",
                    "actions" | "settings" if h.previous == "center" => "center",
                    _ => return self.close_hub(ui),
                };
                self.render_hub(ui, dest);
                return;
            }
            "confirm-close" => {
                let action = h.closing.take();
                self.close_hub(ui);
                match action {
                    Some(Close::Tab(token)) => {
                        if let Some(i) = self.tabs.iter().position(|t| t.token == token) {
                            self.finish_close(ui, i);
                        }
                    }
                    Some(Close::Quit(remember, reopen)) => {
                        self.finish_quit(ui, "quit", remember, reopen)
                    }
                    None => {}
                }
                return;
            }
            "activity" | "grants" => {
                h.scope = value.into();
                h.previous = op.into();
                let mut matching = self
                    .tabs
                    .iter()
                    .filter(|t| t.server_id.as_deref() == Some(value));
                let Some(t) = matching.next() else { return };
                if matching.next().is_some() {
                    self.render_hub(ui, "pick");
                    return;
                }
                if op == "activity" {
                    return self.open_badge(ui, t.id);
                }
                h.subject = format!("tab:{}", t.id);
                self.render_hub(ui, "actions");
                return;
            }
            "tab" | "agent-menu" => {
                let Some(t) = value.parse::<usize>().ok().and_then(|i| self.tabs.get(i)) else {
                    return;
                };
                if op == "tab" {
                    return self.open_badge(ui, t.id);
                }
                h.previous.clear();
                h.subject = format!("tab:{}", t.id);
                self.render_hub(ui, "actions");
                return;
            }
            "stop" if value == "list" => {
                h.scope.clear();
                h.previous.clear();
                self.render_hub(ui, "center");
                return;
            }
            "stop" => {
                self.agents.controller.cancel_command(id);
                return;
            }
            "more" => {
                h.previous = page.to_string();
                if value.starts_with("job:") {
                    let Some(tab) = self
                        .agents
                        .status
                        .activity
                        .iter()
                        .find(|a| a.id == id)
                        .and_then(|a| a.session_id)
                    else {
                        return;
                    };
                    h.subject = format!("tab:{tab}");
                } else {
                    h.subject = value.into();
                }
                self.render_hub(ui, "actions");
                return;
            }
            "save" | "test" => return self.change_rule(ui, op),
            "search" => {
                h.filter = value.to_lowercase();
                self.render_hub(ui, "rules");
                return;
            }
            "reset" => {
                h.config.edit(&h.scope).disabled.clear();
                self.save_config(ui);
                self.render_hub(ui, "rules");
                return;
            }
            "add" => {
                h.edit.clear();
                ui.set_hub_form(RuleForm::default());
                self.render_hub(ui, "edit");
                return;
            }
            "choose" => {}
            _ => return,
        }
        let key = value.split(':').next().unwrap_or("");
        match key {
            "ask" | "sudo" => {
                if h.queue.iter().any(|q| q.id == value) {
                    h.force = value.into();
                }
                self.close_hub(ui);
                return;
            }
            "term" | "view" => return self.go_to(ui, id, key == "view"),
            "pick" if h.previous == "grants" => {
                h.subject = format!("tab:{id}");
                self.render_hub(ui, "actions");
                return;
            }
            "pick" => return self.open_badge(ui, id),
            "job" => {
                if let Some(tab) = self
                    .agents
                    .status
                    .activity
                    .iter()
                    .find(|a| a.id == id)
                    .and_then(|a| a.session_id)
                {
                    self.go_to(ui, tab, true);
                }
                return;
            }
            "stop" => {
                self.agents.controller.cancel_command(id);
                self.close_hub(ui);
                return;
            }
            "local-all" | "sudo-all" | "local-off" | "sudo-off" | "pty-off" | "ssh-off" => {
                let ctl = &self.agents.controller;
                if key == "local-all" && ctl.local.scope().tab == Some(id) {
                    ctl.local.reset();
                } else if key == "sudo-all" {
                    self.core.sessions.revoke_sudo(id);
                } else if let Some(a) = h.principals.iter().find(|p| p.tab == subject && p.id == id)
                {
                    let owner = a.key.as_str();
                    match key {
                        "sudo-off" => self.core.sessions.revoke_sudo_for(subject, owner),
                        "local-off" => ctl.local.forget(subject, owner),
                        _ => ctl.revoke(subject, &a.server_id, owner, key == "pty-off"),
                    }
                }
                h.dirty = true;
                self.close_hub(ui);
                return;
            }
            "hide" | "mute" | "exclude" | "exclude-all" | "configure" => {
                let Some(t) = self.tabs.iter().find(|t| t.id == subject) else {
                    return self.close_hub(ui);
                };
                let Some(w) = h.watches.get_mut(&subject) else {
                    return self.close_hub(ui);
                };
                let Some(hit) = w.hit.clone() else {
                    return self.close_hub(ui);
                };
                if key == "configure" {
                    h.scope.clear();
                    h.filter.clear();
                    self.render_hub(ui, "rules");
                    return;
                }
                if key == "mute" {
                    w.muted.insert(hit.id.clone());
                }
                w.dismiss();
                h.dirty = true;
                if key.starts_with("exclude") {
                    let scope = if key == "exclude" {
                        t.server_id.as_deref().unwrap_or("")
                    } else {
                        ""
                    };
                    let profile = h.config.edit(scope);
                    if !scope.is_empty() {
                        profile.mode = 2;
                    }
                    profile.disabled.insert(hit.id);
                    self.save_config(ui);
                }
                self.close_hub(ui);
                return;
            }
            "copy" | "edit" | "delete" => {
                let rule_id = h.subject.trim_start_matches("rule:");
                if key == "delete" {
                    let p = h.config.edit(&h.scope);
                    p.rules.retain(|v| v.id != rule_id);
                    p.disabled.remove(rule_id);
                    self.save_config(ui);
                    self.render_hub(ui, "rules");
                    return;
                }
                let rule = h
                    .config
                    .custom_rules(&h.scope)
                    .find(|v| v.id == rule_id)
                    .cloned()
                    .or_else(|| {
                        BUILTINS
                            .iter()
                            .find(|b| b.0 == rule_id)
                            .map(|&(id, ru, en, re)| Rule {
                                id: id.into(),
                                name: if r { ru } else { en }.into(),
                                pattern: re.into(),
                                kind: 4,
                                screen: id == "dialog",
                                case: false,
                            })
                    });
                if let Some(v) = rule {
                    h.edit = if key == "edit" { v.id } else { String::new() };
                    ui.set_hub_form(RuleForm {
                        name: v.name.into(),
                        pattern: v.pattern.into(),
                        kind: v.kind.into(),
                        sensitive: v.case,
                        whole: v.screen,
                        ..Default::default()
                    });
                    self.render_hub(ui, "edit");
                }
                return;
            }
            "rules" => {
                h.filter.clear();
                self.render_hub(ui, "rules");
                return;
            }
            "rule" => {
                let rule_id = value.trim_start_matches("rule:");
                let p = h.config.edit(&h.scope);
                if !p.disabled.remove(rule_id) {
                    p.disabled.insert(rule_id.into());
                }
            }
            "mode" => h.config.edit(&h.scope).mode = id.min(2) as u8,
            "delay" => {
                h.config.delay = match h.config.delay {
                    250 => 500,
                    500 => 1000,
                    1000 => 1500,
                    1500 => 2000,
                    2000 => 5000,
                    _ => 250,
                }
            }
            "ai_focus" => h.config.ai_focus = (h.config.ai_focus % 3 + 1) % 3,
            "term_focus" => h.config.term_focus = (h.config.term_focus % 3 + 1) % 3,
            _ => {
                let mut config = serde_json::to_value(&h.config).unwrap();
                if let Some(flag) = config[key].as_bool() {
                    config[key] = (!flag).into();
                    h.config = serde_json::from_value(config).unwrap();
                }
            }
        }
        self.save_config(ui);
        self.render_hub(ui, &page);
    }
}
