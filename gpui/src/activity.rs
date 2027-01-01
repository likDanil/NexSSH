//! GPUI presentation and state adapted from NexSSH PR #29 (963e466).
use super::*;
use crate::{
    agents::{self, Activity, ActivityStatus as Status},
    detection::{BUILTINS, Config, Rule, Watch},
    layout::icon,
};
use nexssh_core::AgentAccess;
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};
#[derive(Clone, Default, PartialEq)]
struct Signal {
    level: i32,
    count: i32,
    key: bool,
    input: bool,
    tip: String,
    pending: i32,
}
#[derive(Default)]
struct EventRow {
    id: String,
    title: String,
    detail: String,
    value: String,
    level: i32,
    section: bool,
    switcher: bool,
    checked: bool,
    more: bool,
    stop: bool,
}
fn tr(r: bool, ru: &'static str, en: &'static str) -> &'static str {
    if r { ru } else { en }
}
fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}
fn command(a: &Activity) -> bool {
    a.tool.starts_with("s3_") || matches!(a.tool.as_str(), "run_command" | agents::local::TOOL)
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
    Many(Vec<u64>),
    Tab(u64),
    Quit,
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
pub(crate) struct Hub {
    config: Config,
    patterns: HashMap<String, regex::Regex>,
    watches: HashMap<u64, Watch>,
    signals: HashMap<u64, Signal>,
    input: Option<Instant>,
    last_scan: Option<Instant>,
    last_sound: Option<Instant>,
    queue: Vec<Pending>,
    page: String,
    parent: Option<Modal>,
    scroll: ScrollHandle,
    waiting_count: i32,
    header: String,
    stop: String,
    draft: Rule,
    confirming_delete: bool,
    fields: Vec<Entity<InputState>>,
    message: String,
    pub(crate) background: bool,
    pub(crate) dirty: bool,
    unread: HashSet<u64>,
    seen: HashSet<u64>,
    principals: Vec<Principal>,
    scope: String,
    filter: String,
    subject: String,
    previous: String,
    closing: Option<Close>,
}
impl Hub {
    pub(crate) fn load(s: &preferences::Settings) -> Self {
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
    pub(crate) fn waiting(&self, id: u64) -> bool {
        self.queue.iter().any(|q| q.job == Some(id))
    }
    fn signal(&self, id: u64) -> Signal {
        self.signals.get(&id).cloned().unwrap_or_default()
    }
    fn combine(&self, signals: impl Iterator<Item = Signal>) -> Signal {
        let mut s = Signal::default();
        if self.config.sidebar {
            for v in signals {
                if !v.tip.is_empty() {
                    if !s.tip.is_empty() {
                        s.tip.push('\n');
                    }
                    s.tip.push_str(&v.tip);
                }
                s.level = s.level.max(v.level);
                s.key |= v.key;
                s.input |= v.input;
                s.pending += v.pending;
                s.count += v.count;
            }
        }
        s
    }
    pub(crate) fn notify(&mut self, w: &Window, sound: bool, attention: bool) {
        #[cfg(not(windows))]
        let _ = (w, attention);
        #[cfg(windows)]
        if attention && self.config.flash && !w.is_window_active() {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = HasWindowHandle::window_handle(w)
                && let RawWindowHandle::Win32(win) = handle.as_raw()
            {
                #[repr(C)]
                struct Flash {
                    size: u32,
                    hwnd: isize,
                    flags: u32,
                    count: u32,
                    timeout: u32,
                }
                #[link(name = "user32")]
                unsafe extern "system" {
                    fn FlashWindowEx(info: *const Flash) -> i32;
                }
                let info = Flash {
                    size: std::mem::size_of::<Flash>() as u32,
                    hwnd: win.hwnd.get(),
                    flags: 2,
                    count: 3,
                    timeout: 0,
                };
                // SAFETY: FlashWindowEx only reads this stack record during the call.
                unsafe {
                    FlashWindowEx(&info);
                }
            }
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
impl Client {
    pub(crate) fn password_hint(&self, tab: &Tab, cw: f32, ch: f32) -> Option<Div> {
        if tab.status != SessionStatus::Connected
            || self.modal.is_some()
            || !self.options.boolean("keyboardIndicators.cursor")
        {
            return None;
        }
        let h = &self.hub;
        let server = tab.server.as_ref().map(|s| s.id.as_str()).unwrap_or("");
        let term = tab.term.try_lock().ok()?;
        let (row, col, width) =
            h.config
                .password_cursor(&term, &h.patterns, server, h.watches.get(&tab.id))?;
        let rows = term.parser.screen().size().0.get();
        drop(term);
        let y = keyboard::hint_top(row, rows, ch)?;
        let badge = self.keyboard_badge(keyboard::Place::Cursor)?;
        let x = 16. + (f32::from(col) * cw).min((f32::from(width) * cw - 117.).max(0.));
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .h(px(23.))
                .px_2()
                .flex()
                .items_center()
                .bg(self.c("elevated"))
                .border_1()
                .border_color(self.c("border"))
                .rounded(px(6.))
                .child(badge),
        )
    }
    pub(crate) fn user_input(&mut self, id: u64) {
        self.hub.input = Some(Instant::now());
        if let Some(t) = self.tabs.iter().find(|t| t.id == id) {
            let watch = self.hub.watches.entry(t.id).or_default();
            self.hub.dirty |= watch.hit.is_some();
            watch.input(&t.term.lock().unwrap());
        }
    }
    pub(crate) fn background_open(&self) -> bool {
        self.modal.is_some()
            || self.active.is_some() && !self.hub.may_switch(self.hub.config.ai_focus)
    }
    fn poll_terminal(&mut self, win: &mut Window, cx: &mut Context<Self>, now: Instant) {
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
            let Ok(mut term) = t.term.try_lock() else {
                continue;
            };
            let w = h.watches.entry(t.id).or_default();
            let had = w.hit.is_some();
            let new = w.scan(
                &mut term,
                &h.config,
                &h.patterns,
                t.server.as_ref().map(|s| s.id.as_str()).unwrap_or(""),
                !self.english,
                now,
            );
            h.dirty |= new || had != w.hit.is_some();
            if new {
                go.get_or_insert(i);
            }
        }
        if let Some(i) = go {
            h.notify(win, h.config.term_sound, true);
            if h.may_switch(h.config.term_focus)
                && self.modal.is_none()
                && h.queue.is_empty()
                && win.is_window_active()
            {
                let id = self.tabs[i].id;
                if self.active != Some(id) {
                    self.select(Some(id), win, cx);
                }
            }
        }
    }
    pub(super) fn queue_requests(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let h = &mut self.hub;
        let old = h.queue.len();
        h.queue.retain(|q| {
            if q.id.starts_with("ask:") {
                self.integration
                    .status
                    .requests
                    .iter()
                    .any(|a| a.id == number(&q.id))
            } else {
                self.pending.iter().any(|(_, id, _)| *id == number(&q.id))
            }
        });
        h.dirty |= old != h.queue.len();
        let before = h.queue.len();
        let deferred = !h.may_switch(h.config.ai_focus);
        for req in &self.integration.status.requests {
            if h.queue
                .iter()
                .any(|q| q.id.starts_with("ask:") && number(&q.id) == req.id)
            {
                continue;
            }
            let tab = req.tab.or_else(|| {
                self.tabs
                    .iter()
                    .find(|t| t.server.as_ref().map(|s| s.id.as_str()) == Some(&req.server_id))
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
        for (tab, id, p) in &self.pending {
            if let Some(t) = self.tabs.iter().find(|t| t.id == *tab)
                && let Prompt::Sudo { agent, command, .. } = p
            {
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
        // Bind the display to the oldest matching running command. All decisions
        // still go through the unique prompt id, never the displayed name or text.
        for q in &mut h.queue {
            if q.job.is_none() && q.id.starts_with("sudo:") {
                q.job = self
                    .integration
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

        if h.queue.len() > before {
            h.dirty = true;
            h.notify(win, h.config.ai_sound, true);
        }
        if self.modal.is_some() {
            return;
        }
        if let Some(index) = self.pending.iter().position(|(tab, _, p)| {
            !matches!(p, Prompt::Sudo { .. })
                && (self.active == Some(*tab) || self.active.is_none())
        }) {
            let (sid, id, p) = self.pending.remove(index).unwrap();
            if self.active != Some(sid) {
                self.select(Some(sid), win, cx)
            }
            self.dialog(Kind::Auth(id, p), win, cx);
            return;
        }
        if !deferred && let Some(q) = h.queue.iter().find(|q| !q.deferred) {
            let id = q.id.clone();
            self.open_request(&id, win, cx);
        }
    }
    fn open_request(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(q) = self.hub.queue.iter_mut().find(|q| q.id == id) else {
            return;
        };
        q.deferred = true;
        let tab = q.tab;
        if let Some(tab) = tab
            && self.active != Some(tab)
            && self.tabs.iter().any(|t| t.id == tab)
        {
            self.select(Some(tab), w, cx);
        }
        if id.starts_with("ask:") {
            if let Some(req) = self
                .integration
                .status
                .requests
                .iter()
                .find(|r| r.id == number(id))
                .cloned()
            {
                self.dialog(Kind::Permission(Box::new(req)), w, cx)
            }
        } else if let Some((_, id, p)) = self
            .pending
            .iter()
            .find(|(_, i, _)| *i == number(id))
            .cloned()
        {
            self.dialog(Kind::Auth(id, p), w, cx);
        }
    }
    pub(super) fn defer_request(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .modal
            .as_ref()
            .and_then(|m| self.countdown(m))
            .is_none()
        {
            return;
        }
        self.modal = None;
        w.focus(&self.focus);
        self.next_prompt(w, cx);
        cx.notify();
    }
    pub(super) fn countdown(&self, m: &Modal) -> Option<String> {
        let id = match &m.kind {
            Kind::Auth(id, Prompt::Sudo { .. }) => format!("sudo:{id}"),
            Kind::Permission(req) => format!("ask:{}", req.id),
            _ => return None,
        };
        self.hub
            .queue
            .iter()
            .find(|q| q.id == id)
            .map(|q| clock(q.left() * 1000))
    }
    pub(crate) fn activity_tick(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.bind_s3_activity();
        self.poll_terminal(win, cx, Instant::now());
        self.queue_requests(win, cx);
        self.next_edit_prompt(win, cx);
        if !self.hub.dirty
            && self.hub.queue.is_empty()
            && self.integration.status.activity.is_empty()
            && self.hub.signals.is_empty()
            && self.pending.is_empty()
        {
            return;
        }
        let h = &mut self.hub;
        let r = !self.english;
        let mut signals = HashMap::new();
        let mut header = String::new();
        let mut stop = String::new();
        let mut beep = false;
        let list = &self.integration.status.activity;
        h.seen.retain(|id| list.iter().any(|a| a.id == *id));
        h.unread.retain(|id| h.seen.contains(id));
        h.watches
            .retain(|id, _| self.tabs.iter().any(|t| t.id == *id));
        let reading = win.is_window_active()
            && self.modal.is_none()
            && !self.commands_collapsed
            && !self.integration.hidden
            && self.options.boolean("showAgentCommands");
        let mut count = h.queue.len() as i32;
        let ctl = &self.integration.controller;
        h.principals.retain(|p| {
            self.tabs.iter().any(|t| t.id == p.tab)
                && (list.iter().any(|a| a.id == p.id)
                    || ctl.grants(p.tab, &p.server_id, &p.key) != (false, false)
                    || self.core.sessions.has_sudo_for(p.tab, &p.key)
                    || ctl.local.granted(p.tab, &p.key))
        });
        for a in list {
            if let Some(tab) = a.session_id
                && !a.tool.starts_with("s3_")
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
        for t in &self.tabs {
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
                    .integration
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
                    if self.active == Some(t.id) && reading {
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
            if self.active == Some(t.id)
                && let Some(a) = current.or(latest)
            {
                header = caption(a, r);
                if let Some((bytes, lines, clipped)) = ctl.output_summary(a.id)
                    && bytes > 32 * 1024
                {
                    let unit = if r { "КиБ" } else { "KiB" };
                    let label = if r { "строк" } else { "lines" };
                    header.push_str(&format!(
                        " · {:.1} {unit} · {label} {lines}",
                        bytes as f64 / 1024.
                    ));
                    if clipped {
                        header.push_str(if r {
                            " · достигнут лимит хранения"
                        } else {
                            " · storage limit reached"
                        });
                    }
                }
                if running > 0 && !a.tool.starts_with("s3_") {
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
            if !t.remote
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
                if self.active == Some(t.id) && s.pending == 1 {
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
            if self
                .pending
                .iter()
                .any(|(id, _, p)| *id == t.id && !matches!(p, Prompt::Sudo { .. }))
            {
                s.input = true;
                count += 1;
            }
            if t.link.alert && !t.link.requires_login {
                count += 1;
            }
            if t.link.requires_login {
                count += 1;
                s.input = true;
            }
            s.key = self.core.sessions.sudo_active(t.id);
            if s.key {
                s.level = s.level.max(1);
            }
            s.tip = tips.join("\n");
            if !h.config.badges {
                s.level = 0;
            }
            if s != Signal::default() {
                signals.insert(t.id, s);
            }
        }

        if beep {
            h.notify(win, true, false);
        }
        if h.dirty
            || count != h.waiting_count
            || signals != h.signals
            || h.header != header
            || h.stop != stop
            || !h.queue.is_empty()
            || h.page == "center"
        {
            h.dirty = false;
            h.waiting_count = count;
            h.header = header;
            h.stop = stop;
            h.signals = signals;
            cx.notify();
        }
    }
    pub(crate) fn notification_items(&self)->Vec<serde_json::Value>{
        if !matches!(self.modal.as_ref().map(|m|&m.kind),Some(dialogs::Kind::Activity)) || self.hub.page!="center" {return vec![];}
        self.event_rows("center").1.into_iter().map(|r|serde_json::json!({"id":r.id,"name":r.title,"detail":r.detail,"level":r.level,"section":r.section})).collect()
    }
    pub(crate) fn notification_choose(&mut self,key:&str,w:&mut Window,cx:&mut Context<Self>){
        if self.notification_items().iter().any(|item|item["id"]==key && item["section"]==false){self.hub_action("choose",key,w,cx);}
    }
    pub(crate) fn notification_center(&self)->bool { self.hub.page=="center" }
    fn event_rows(&self, page: &str) -> (String, Vec<EventRow>) {
        let h = &self.hub;
        let r = !self.english;
        let id = number(&h.subject);
        let tab = self.tabs.iter().find(|t| t.id == id);
        let name = tab.map_or("", |t| t.title.as_str());
        let mut rows = Vec::new();
        let title = match page {
            "center" => {
                if h.waiting_count > 0 {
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
                    if t.remote && (t.link.alert || t.link.requires_login) {
                        rows.push(EventRow {
                            level: if t.link.recovered.is_some() { 2 } else { 4 },
                            detail: t.link.text(!r),
                            ..row(&format!("term:{}", t.id), &t.title)
                        });
                    }
                    if let Some(hit) = h.watches.get(&t.id).and_then(|w| w.hit.as_ref()) {
                        rows.push(EventRow {
                            more: true,
                            level: 5,
                            detail: hit.name.as_str().into(),
                            ..row(&format!("term:{}", t.id), &t.title)
                        });
                    }
                    if self
                        .pending
                        .iter()
                        .any(|(id, _, p)| *id == t.id && !matches!(p, Prompt::Sudo { .. }))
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
                    for a in self.integration.status.activity.iter().filter(|a| {
                        command(a)
                            && !a.tool.starts_with("s3_")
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
                            ),
                            ..option(&format!("job:{}", a.id), &t.title, &elapsed(a))
                        });
                    }
                }
                let mut first_s3 = true;
                for a in self
                    .integration
                    .status
                    .activity
                    .iter()
                    .filter(|a| a.tool.starts_with("s3_"))
                {
                    if first_s3 {
                        rows.push(section(tr(
                            r,
                            "S3 · Последние операции",
                            "S3 · Recent operations",
                        )));
                        first_s3 = false;
                    }
                    let level = match a.status {
                        Status::Waiting => 5,
                        Status::Running => 3,
                        Status::Failed | Status::Denied => 4,
                        _ => 2,
                    };
                    let key = if self.buckets.iter().any(|b| b.tag() == a.server_id) {
                        format!("job:{}", a.id)
                    } else {
                        String::new()
                    };
                    rows.push(EventRow {
                        level,
                        section: key.is_empty(),
                        detail: format!(
                            "{} · {}{}",
                            a.tool,
                            a.detail,
                            a.error
                                .as_ref()
                                .map(|e| format!(" · {e}"))
                                .unwrap_or_default()
                        ),
                        ..option(&key, &a.server_name, &caption(a, r))
                    });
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
                if tab.is_some_and(|t| t.server.is_some()) {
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
            "actions" => {
                let ctl = &self.integration.controller;
                let local = tab.is_some_and(|t| !t.remote);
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
                            "Отозвать полный доступ к ПК",
                            "Revoke full access to this PC",
                        ),
                    ));
                }

                let mut sudo = false;
                for a in self
                    .integration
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
                        (
                            can_sudo,
                            "sudo-off",
                            if self.core.sessions.all_for(id, key) {
                                tr(
                                    r,
                                    "Отозвать полный доступ с sudo",
                                    "Revoke full access including sudo",
                                )
                            } else {
                                tr(r, "Отозвать sudo", "Revoke sudo")
                            },
                        ),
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
                for (i, t) in self.tabs.iter().enumerate().filter(|(_, t)| {
                    t.server.as_ref().map(|s| s.id.as_str()) == Some(h.scope.as_str())
                }) {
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
                    .integration
                    .status
                    .activity
                    .iter()
                    .filter(|a| command(a) && a.status == Status::Running)
                {
                    if let Some(t) = self.tabs.iter().find(|t| {
                        Some(t.id) == a.session_id
                            && !matches!(h.closing,Some(Close::Tab(token)) if t.id!=token)
                            && !matches!(&h.closing,Some(Close::Many(slots)) if !slots.contains(&t.slot))
                    }) {
                        rows.push(EventRow {
                            section: true,
                            detail: a.detail.as_str().into(),
                            ..option("", &format!("{} · {}", t.title, a.agent), &elapsed(a))
                        });
                    }
                }
                let mut unsent = false;
                for e in self.edits.list() {
                    if let Some(t) = self.tabs.iter().find(|t| {
                        t.id == e.session_id
                            && !matches!(h.closing,Some(Close::Tab(token)) if t.id!=token)
                            && !matches!(&h.closing,Some(Close::Many(slots)) if !slots.contains(&t.slot))
                    }) && self.edits.unsent(e.id) {
                        unsent=true;
                        rows.push(EventRow {
                            detail:e.remote_path,
                            ..option(&format!("local-copy:{}",e.id), &format!("{} · {}",t.title,e.name), crate::i18n::ui("edit.reveal"))
                        });
                    }
                }
                match (&h.closing, unsent) {
                    (Some(Close::Many(_)), true) => tr(
                        r,
                        "Закрыть вкладки с несохранёнными файлами?",
                        "Close tabs with unsaved files?",
                    ),
                    (Some(Close::Tab(_)), true) => tr(
                        r,
                        "Закрыть вкладку с несохранёнными файлами?",
                        "Close tab with unsaved files?",
                    ),
                    (_, true) => tr(
                        r,
                        "Выйти из NexSSH с несохранёнными файлами?",
                        "Quit NexSSH with unsaved files?",
                    ),
                    (Some(Close::Many(_)), false) => tr(
                        r,
                        "Закрыть вкладки с активными командами ИИ?",
                        "Close tabs with running AI commands?",
                    ),
                    (Some(Close::Tab(_)), false) => tr(
                        r,
                        "Закрыть вкладку с активной командой ИИ?",
                        "Close tab with a running AI command?",
                    ),
                    (_, false) => tr(
                        r,
                        "Выйти из NexSSH во время работы ИИ?",
                        "Quit NexSSH while AI is working?",
                    ),
                }
            }
            "edit" if !h.draft.id.is_empty() => tr(r, "Изменить шаблон", "Edit rule"),
            "edit" if !h.draft.name.is_empty() => tr(r, "Копия шаблона", "Duplicate rule"),
            "edit" => tr(r, "Новый шаблон", "New rule"),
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
            _ => unreachable!("unknown activity page {page}"),
        };
        let mut title = title.to_string();
        if matches!(page, "rules" | "edit")
            && !h.scope.is_empty()
            && let Some(s) = self.core.store.get(&h.scope)
        {
            title += &format!(" · {}", s.name);
        }

        (title, rows)
    }
    fn save_config(&mut self) {
        self.options.value["activityCenter"] = serde_json::to_value(&self.hub.config).unwrap();
        self.hub.patterns = self.hub.config.compile();
        for t in &self.tabs {
            if let Some(w) = self.hub.watches.get_mut(&t.id) {
                if !self.hub.config.enabled
                    || self
                        .hub
                        .config
                        .profile(t.server.as_ref().map(|s| s.id.as_str()).unwrap_or(""))
                        .mode
                        == 1
                {
                    w.input(&t.term.lock().unwrap());
                } else {
                    w.rescan();
                }
            }
        }
        self.hub.dirty = true;
        self.save();
    }
}

#[path = "activity_view.rs"]
mod view;

impl Client {
    pub(crate) fn close_set(
        &mut self,
        slots: Vec<u64>,
        accepted: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids = self
            .tabs
            .iter()
            .filter(|t| !t.pinned && slots.contains(&t.slot))
            .map(|t| t.id)
            .collect::<Vec<_>>();
        let running = self.integration.status.activity.iter().any(|a| {
            command(a)
                && a.status == Status::Running
                && a.session_id.is_some_and(|id| ids.contains(&id))
        });
        let unsent = self
            .edits
            .list()
            .iter()
            .any(|e| ids.contains(&e.session_id) && self.edits.unsent(e.id));
        if !accepted && (running || unsent) {
            self.hub.closing = Some(Close::Many(slots));
            self.activity_page("close", w, cx);
            self.hub.message = self.close_warning(running, unsent);
            return;
        }
        if self.active.is_some_and(|id| ids.contains(&id)) {
            let other = self
                .tabs
                .iter()
                .rev()
                .find(|t| !ids.contains(&t.id))
                .map(|t| t.id);
            self.select(other, w, cx)
        }
        for id in ids {
            self.finish_close(id, w, cx)
        }
        self.next_prompt(w, cx)
    }
    pub(crate) fn guard_activity(
        &mut self,
        tab: Option<u64>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let running = self.integration.status.activity.iter().any(|a| {
            command(a)
                && a.status == Status::Running
                && a.session_id.is_some()
                && (tab.is_none() || tab == a.session_id)
        });
        let unsent = self
            .edits
            .list()
            .iter()
            .any(|e| tab.is_none_or(|id| id == e.session_id) && self.edits.unsent(e.id));
        if !running && !unsent {
            return false;
        }
        if self.hub.page != "close" {
            self.hub.closing = Some(tab.map_or(Close::Quit, Close::Tab));
            self.activity_page("close", w, cx);
            self.hub.message = self.close_warning(running, unsent);
        }
        true
    }
    fn close_warning(&self, running: bool, unsent: bool) -> String {
        let mut lines = Vec::new();
        if running {
            lines.push(self.tr(
                "Получение вывода прервётся. Удалённый процесс может продолжить работу.",
                "Output will stop. The remote process may continue running.",
            ));
        }
        if unsent {
            lines.push(crate::i18n::ui("gpui.unsavedFiles"));
        }
        lines.join("\n")
    }
    pub(super) fn close_activity(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.hub.page.clear();
        self.hub.fields.clear();
        self.hub.closing = None;
        self.modal = self.hub.parent.take();
        w.focus(&self.focus);
        cx.notify();
    }
    pub(crate) fn activity_page(&mut self, page: &str, w: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.modal.as_ref().map(|m| &m.kind), Some(Kind::Activity)) {
            self.hub.parent = self.modal.take();
            self.dialog(Kind::Activity, w, cx);
        }
        let h = &mut self.hub;
        h.message.clear();
        if h.page != page {
            h.scroll = ScrollHandle::new();
        }
        h.page = page.into();
        h.confirming_delete = false;
        h.fields.clear();
        let initial = match page {
            "rules" => vec![h.filter.clone()],
            "edit" => vec![h.draft.name.clone(), h.draft.pattern.clone(), String::new()],
            _ => vec![],
        };
        let ru = !self.english;
        for (i, value) in initial.into_iter().enumerate() {
            let placeholder = if page == "rules" {
                tr(ru, "Найти шаблон", "Find a rule")
            } else {
                [
                    tr(
                        ru,
                        "Например, подтверждение установки",
                        "Installation prompt",
                    ),
                    tr(ru, "Текст, который нужно найти", "Text to match"),
                    tr(
                        ru,
                        "Вставьте пример вывода терминала",
                        "Paste sample terminal output",
                    ),
                ][i]
            };
            let field = cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            });
            if page == "edit" {
                cx.subscribe_in(&field, w, |v, _, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        v.hub.message.clear();
                        v.hub.confirming_delete = false;
                        cx.notify()
                    }
                })
                .detach();
            }
            if page == "rules" {
                cx.subscribe_in(&field, w, |v, input, event, _, cx| {
                    if matches!(event, InputEvent::Change)
                        && v.hub.page == "rules"
                        && v.hub.fields.first() == Some(input)
                    {
                        v.hub.filter = input.read(cx).value().to_lowercase();
                        v.hub.scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify()
                    }
                })
                .detach();
            }
            h.fields.push(field);
        }
        w.focus(&self.focus);
        cx.notify()
    }
    pub(crate) fn activity_settings(
        &mut self,
        scope: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.modal.as_ref().map(|m| &m.kind), Some(Kind::Activity)) {
            self.close_activity(w, cx);
        }
        if !matches!(self.modal.as_ref().map(|m| &m.kind), Some(Kind::Settings)) {
            let parent = self
                .modal
                .take()
                .filter(|m| matches!(m.kind, Kind::Edit(_)))
                .map(Box::new);
            self.dialog(Kind::Settings, w, cx);
            self.modal.as_mut().unwrap().return_modal = parent;
        }
        let m = self.modal.as_mut().unwrap();
        m.page = panels::NOTIFICATIONS;
        m.notification_scope = scope.to_owned();
        m.scroll = ScrollHandle::new();
        m.pick = None;
        m.error.clear();
        w.focus(&self.focus);
        cx.notify();
    }
    fn notification_rules(&mut self, scope: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.hub.scope = scope.to_string();
        self.hub.filter.clear();
        self.activity_page("rules", w, cx);
    }
    fn go_to(&mut self, id: u64, ai: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.hub.page.is_empty() {
            self.close_activity(w, cx)
        }
        if self.tabs.iter().any(|t| t.id == id) {
            if self.active != Some(id) {
                self.select(Some(id), w, cx)
            }
            if ai {
                self.commands_collapsed = false;
                self.integration.hidden = false
            }
            w.focus(&self.focus);
            self.next_prompt(w, cx);
        }
    }
    fn open_badge(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        let q = self
            .hub
            .queue
            .iter()
            .find(|q| q.tab == Some(id))
            .map(|q| q.id.clone());
        if let Some(q) = q {
            if !self.hub.page.is_empty() {
                self.close_activity(w, cx)
            }
            self.open_request(&q, w, cx);
        } else {
            self.go_to(id, true, w, cx)
        }
    }
    fn change_rule(&mut self, op: &str, w: &mut Window, cx: &mut Context<Self>) {
        let r = !self.english;
        let h = &mut self.hub;
        let mut rule = h.draft.clone();
        rule.name = h.fields[0].read(cx).value().trim().into();
        rule.pattern = h.fields[1].read(cx).value().to_string();
        let sample = h.fields[2].read(cx).value();
        if rule.pattern.trim().is_empty() || rule.pattern.len() > 1024 || rule.name.len() > 128 {
            h.message = tr(
                r,
                "Введите шаблон до 1024 байт и короткое название.",
                "Enter a pattern up to 1024 bytes and a short name.",
            )
            .into();
            return;
        }
        let Ok(re) = rule.compile() else {
            h.message = tr(
                r,
                "Проверьте выражение. Пустые совпадения запрещены.",
                "Invalid expression or empty match.",
            )
            .into();
            return;
        };
        if op == "test" {
            h.message = if sample.is_empty() {
                tr(r, "Введите пример для проверки", "Enter a sample to test")
            } else if re.is_match(&sample) {
                tr(r, "Совпадение", "Match")
            } else {
                tr(r, "Нет совпадения", "No match")
            }
            .into();
            return;
        }
        if rule.name.is_empty() {
            h.message = tr(r, "Введите название", "Enter a name").into();
            return;
        }
        let profile = h.config.edit(&h.scope);
        if rule.id.is_empty() {
            rule.id = format!("user-{}", agents::now_ms());
            profile.rules.push(rule)
        } else if let Some(old) = profile.rules.iter_mut().find(|v| v.id == rule.id) {
            *old = rule
        }
        h.filter.clear();
        self.save_config();
        self.activity_page("rules", w, cx);
    }
    fn hub_action(&mut self, op: &str, value: &str, win: &mut Window, cx: &mut Context<Self>) {
        let r = !self.english;
        let h = &mut self.hub;
        let page = h.page.clone();
        h.message.clear();
        let id = number(value);
        let subject = number(&h.subject);
        match op {
            "center" => {
                h.scope.clear();
                h.previous.clear();
                return self.activity_page("center", win, cx);
            }
            "settings" => return self.activity_settings(value, win, cx),
            "back" => {
                let dest = match page.as_str() {
                    "edit" => "rules",
                    "rules" => return self.close_activity(win, cx),
                    "actions" if h.previous == "center" => "center",
                    _ => return self.close_activity(win, cx),
                };
                return self.activity_page(dest, win, cx);
            }
            "confirm-close" => {
                let closing = h.closing.take();
                self.close_activity(win, cx);
                match closing {
                    Some(Close::Many(slots)) => self.close_set(slots, true, win, cx),
                    Some(Close::Tab(tab)) => self.finish_close(tab, win, cx),
                    Some(Close::Quit) => {
                        self.snapshot_tabs(false);
                        self.core.sessions.close_all();
                        win.remove_window();
                    }
                    None => {}
                }
                return;
            }
            "agent-menu" => {
                h.subject = value.into();
                h.previous.clear();
                return self.activity_page("actions", win, cx);
            }
            "tab" => return self.open_badge(id, win, cx),
            "activity" | "grants" => {
                h.scope = value.into();
                h.previous = op.into();
                let mut matching = self
                    .tabs
                    .iter()
                    .filter(|t| t.server.as_ref().map(|s| s.id.as_str()) == Some(value));
                let Some(t) = matching.next() else { return };
                if matching.next().is_some() {
                    self.activity_page("pick", win, cx);
                    return;
                }
                if op == "activity" {
                    return self.open_badge(t.id, win, cx);
                }
                h.subject = format!("tab:{}", t.id);
                self.activity_page("actions", win, cx);
                return;
            }
            "stop" if value == "list" => {
                h.scope.clear();
                h.previous.clear();
                self.activity_page("center", win, cx);
                return;
            }
            "stop" => {
                self.integration.controller.cancel_command(id);
                return;
            }
            "more" => {
                h.previous = page.to_string();
                if value.starts_with("job:") {
                    let Some(tab) = self
                        .integration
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
                self.activity_page("actions", win, cx);
                return;
            }

            "save" | "test" => return self.change_rule(op, win, cx),
            "reset" => {
                h.config.edit(&h.scope).disabled.clear();
                self.save_config();
                return;
            }
            "add" => {
                h.draft = Rule::default();
                return self.activity_page("edit", win, cx);
            }
            "choose" => {}
            _ => return,
        }
        let key = value.split(':').next().unwrap_or("");
        match key {
            "ask" | "sudo" => {
                self.close_activity(win, cx);
                self.open_request(value, win, cx);
                return;
            }
            "local-copy" => {
                if let Some(e) = self.edits.get(id) {
                    cx.reveal_path(std::path::Path::new(&e.local_path));
                }
                self.hub.message = crate::i18n::ui("gpui.unsavedFiles").into();
                return;
            }
            "term" | "view" => return self.go_to(id, key == "view", win, cx),
            "pick" if h.previous == "grants" => {
                h.subject = format!("tab:{id}");
                self.activity_page("actions", win, cx);
                return;
            }
            "pick" => return self.open_badge(id, win, cx),
            "job" => {
                if let Some(a) = self
                    .integration
                    .status
                    .activity
                    .iter()
                    .find(|a| a.id == id && a.tool.starts_with("s3_"))
                    && let Some(p) = self
                        .buckets
                        .iter()
                        .find(|b| b.tag() == a.server_id)
                        .cloned()
                {
                    self.close_activity(win, cx);
                    self.open_bucket(p, false, win, cx);
                    self.commands_collapsed = false;
                    self.integration.hidden = false;
                    return;
                }
                if let Some(tab) = self
                    .integration
                    .status
                    .activity
                    .iter()
                    .find(|a| a.id == id)
                    .and_then(|a| a.session_id)
                {
                    self.go_to(tab, true, win, cx);
                }
                return;
            }
            "stop" => {
                self.integration.controller.cancel_command(id);
                self.close_activity(win, cx);
                return;
            }
            "local-all" | "sudo-all" | "local-off" | "sudo-off" | "pty-off" | "ssh-off" => {
                let ctl = &self.integration.controller;
                if key == "local-all" && ctl.local.scope().tab == Some(id) {
                    h.dirty = true;
                    self.local_mode("ask");
                    self.close_activity(win, cx);
                    return;
                }
                if key == "sudo-all" {
                    self.core.sessions.revoke_sudo(id);
                } else if let Some(a) = h.principals.iter().find(|p| p.tab == subject && p.id == id)
                {
                    let owner = a.key.as_str();
                    match key {
                        "sudo-off" => self.core.sessions.revoke_sudo_for(subject, owner),
                        "local-off" => ctl.local.forget(subject, owner),
                        _ => {
                            ctl.revoke(subject, &a.server_id, owner, key == "pty-off");
                            self.core.sessions.forget_agent_shell(subject, owner);
                        }
                    }
                }
                h.dirty = true;
                self.close_activity(win, cx);
                return;
            }
            "hide" | "mute" | "exclude" | "exclude-all" | "configure" => {
                let Some(t) = self.tabs.iter().find(|t| t.id == subject) else {
                    return self.close_activity(win, cx);
                };
                let Some(w) = h.watches.get_mut(&subject) else {
                    return self.close_activity(win, cx);
                };
                let Some(hit) = w.hit.clone() else {
                    return self.close_activity(win, cx);
                };
                if key == "configure" {
                    self.activity_settings("", win, cx);
                    self.notification_rules("", win, cx);
                    return;
                }
                if key == "mute" {
                    w.muted.insert(hit.id.clone());
                }
                w.dismiss();
                h.dirty = true;
                if key.starts_with("exclude") {
                    let scope = if key == "exclude" {
                        t.server.as_ref().map(|s| s.id.as_str()).unwrap_or("")
                    } else {
                        ""
                    };
                    let profile = h.config.edit(scope);
                    if !scope.is_empty() {
                        profile.mode = 2;
                    }
                    profile.disabled.insert(hit.id);
                    self.save_config();
                }
                self.close_activity(win, cx);
                return;
            }
            "copy" | "edit" | "delete" => {
                let Some((_, rule_id)) = value.split_once(':') else {
                    return;
                };
                if key != "copy"
                    && !h
                        .config
                        .profile(&h.scope)
                        .rules
                        .iter()
                        .any(|v| v.id == rule_id)
                {
                    return;
                }
                if key == "delete" {
                    let p = h.config.edit(&h.scope);
                    p.rules.retain(|v| v.id != rule_id);
                    p.disabled.remove(rule_id);
                    self.save_config();
                    self.activity_page("rules", win, cx);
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
                    h.draft = v;
                    if key == "copy" {
                        h.draft.id.clear();
                        let suffix = tr(r, " (копия)", " (copy)");
                        while h.draft.name.len() + suffix.len() > 128 {
                            h.draft.name.pop();
                        }
                        h.draft.name.push_str(suffix);
                    }
                    self.activity_page("edit", win, cx);
                }
                return;
            }
            "rule" => {
                let rule_id = value.trim_start_matches("rule:");
                let p = h.config.edit(&h.scope);
                if !p.disabled.remove(rule_id) {
                    p.disabled.insert(rule_id.into());
                }
            }
            _ => return,
        }
        self.save_config();
        cx.notify();
    }
}

impl Client {
    fn sample_command(&mut self, tab: u64) {
        assert!(self.smoke);
        self.integration.status.activity.push(Activity {
            id: 93,
            at: 0,
            agent: "test".into(),
            server_id: String::new(),
            server_name: String::new(),
            tool: "run_command".into(),
            detail: "fixture".into(),
            status: Status::Running,
            session_id: Some(tab),
            started_at: None,
            exit_code: None,
            duration_ms: None,
            error: None,
        });
    }
    // A render-only fixture for Windows UI checks, with no listener or agent connection.
    pub(crate) fn exercise_bucket_activity(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke);
        let p = crate::buckets::Profile {
            id: "fixture-s3".into(),
            name: "Test storage".into(),
            bucket: "test-bucket".into(),
            ..Default::default()
        };
        let tag = p.tag();
        let id = self.bucket_tab(p, w, cx);
        self.select(Some(id), w, cx);
        self.options.value["agentsEnabled"] = true.into();
        self.options.value["showAgentCommands"] = true.into();
        self.sample_command(id);
        let a = self.integration.status.activity.last_mut().unwrap();
        a.tool = "s3_read_image".into();
        a.detail = "s3://test-bucket/photo.png".into();
        a.server_id = tag;
        a.session_id = None;
        a.status = Status::Done;
        self.activity_tick(w, cx);
        assert!(self.command_text().unwrap().contains("s3_read_image"));
        assert!(
            self.event_rows("center")
                .1
                .iter()
                .any(|r| r.detail.contains("photo.png"))
        );
        self.close(id, w, cx);
        self.activity_tick(w, cx);
        assert!(
            self.event_rows("center")
                .1
                .iter()
                .any(|r| r.detail.contains("photo.png"))
        );
    }
    pub(crate) fn preview_commands(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke);
        self.sample_command(self.active.unwrap());
        self.options.value["agentsEnabled"] = true.into();
        self.options.value["showAgentCommands"] = true.into();
        let entry = self.integration.status.activity.last_mut().unwrap();
        entry.status = Status::Done;
        entry.detail = "echo NexSSH".into();
        entry.duration_ms = Some(120);
        entry.exit_code = Some(0);
        self.activity_tick(w, cx);
        cx.notify();
    }
    // Exercised only by --smoke with its isolated in-memory test profile.
    pub(crate) fn exercise_activity(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke);
        let tab = self.active.unwrap();
        self.user_input(tab);
        for id in [91, 92] {
            self.pending.push_back((
                tab,
                id,
                Prompt::Sudo {
                    can_remember: true,
                    agent: format!("test-{id}"),
                    server: "fixture".into(),
                    host: "localhost".into(),
                    user: "test".into(),
                    command: "sudo true".into(),
                },
            ));
        }
        self.activity_tick(w, cx);
        assert!(self.modal.is_none());
        assert_eq!(self.hub.waiting_count, 2);
        let deadline = self.hub.queue[0].expires;
        self.open_badge(tab, w, cx);
        assert_eq!(self.modal.as_ref().unwrap().prompt_id(), Some(91));
        self.defer_request(w, cx);
        assert!(self.modal.is_none());
        self.hub_action("center", "", w, cx);
        self.hub_action("choose", "sudo:92", w, cx);
        assert_eq!(self.modal.as_ref().unwrap().prompt_id(), Some(92));
        self.dismiss(w, cx);
        self.activity_tick(w, cx);
        assert_eq!(self.hub.waiting_count, 1);
        assert_eq!(self.hub.queue[0].expires, deadline);
        self.open_badge(tab, w, cx);
        self.dismiss(w, cx);
        self.sample_command(tab);
        self.activity_tick(w, cx);
        assert_eq!(self.hub.signal(tab).level, 3);
        self.close(tab, w, cx);
        assert_eq!(self.hub.page, "close");
        self.dismiss(w, cx);
        assert!(!self.request_close(w, cx));
        self.dismiss(w, cx);
        assert_eq!(self.active, Some(tab));
        self.integration.status.activity.clear();
        self.hub.input = None;
        self.hub.dirty = true;
        self.activity_tick(w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Hub, Instant, Signal};
    #[test]
    fn focus_respects_recent_keystrokes() {
        let mut hub = Hub::default();
        assert!(hub.may_switch(hub.config.ai_focus));
        assert!(!hub.may_switch(hub.config.term_focus));
        hub.input = Some(Instant::now());
        assert!(!hub.may_switch(1));
        assert!(hub.may_switch(2));
        hub.input = Some(Instant::now() - Duration::from_secs(4));
        assert!(hub.may_switch(1));
        assert!(!hub.may_switch(0));
    }
    #[test]
    fn combine_preserves_highest_priority_and_counts() {
        let mut hub = Hub::default();
        let data = [
            Signal {
                level: 3,
                count: 1,
                key: true,
                ..Default::default()
            },
            Signal {
                level: 5,
                count: 1,
                pending: 1,
                input: true,
                ..Default::default()
            },
        ];
        let signal = hub.combine(data.clone().into_iter());
        assert!(signal.input && signal.key);
        assert_eq!((signal.level, signal.count, signal.pending), (5, 2, 1));
        hub.config.sidebar = false;
        assert!(hub.combine(data.into_iter()) == Signal::default());
    }
}
