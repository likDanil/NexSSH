//! Home dashboard. TCP reachability is never used to infer authentication or load.
use super::*;
use dialogs::Kind;
use futures_util::{StreamExt, stream};
use gpui::prelude::*;
use layout::{icon, row};
use nexssh_core::model::ResourceMonitoring;
use std::collections::HashMap;
use std::time::Instant;
mod extension_tree;

#[derive(Default)]
pub(super) struct Overview {
    checks: HashMap<String, Check>,
    pub(super) batch: Option<tokio::task::JoinHandle<()>>,
    hidden: bool,
    narrow_list: bool,
    hour: bool,
    pinned_only: bool,
}

pub(super) struct Check {
    id: String,
    host: String,
    port: u16,
    at: Instant,
    ms: Option<u64>,
}

fn direct(s: &Server) -> bool {
    s.jump_host.is_none() && s.resource_monitoring != ResourceMonitoring::Off
}

impl Overview {
    pub fn receive(&mut self, check: Check) {
        self.checks.insert(check.id.clone(), check);
    }

    fn result(&self, s: &Server) -> Option<&Check> {
        self.checks.get(&s.id).filter(|c| {
            direct(s) && c.host == s.host && c.port == s.port && c.at.elapsed().as_secs() < 60
        })
    }
}

impl Client {
    pub(super) fn live_slot(&self, s: &Server) -> Option<usize> {
        self.tabs.iter().position(|t| {
            t.remote && t.status == SessionStatus::Connected && t.server.as_ref().is_some_and(|p| {
                p.id == s.id && p.host == s.host && p.port == s.port
                    && p.user == s.user && p.jump_host == s.jump_host
            })
        })
    }

    pub(super) fn overview_running(&self) -> bool {
        !self.overview.hidden
            && !self.overview.narrow_list
            && !self.options.boolean("overviewPaused")
            && self.options.text("overviewView") != "list"
    }

    pub(super) fn overview_tick(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.active.is_some() {
            return;
        }
        let hidden = window_frame::is_hidden(w);
        let width = self.viewport_width - if self.sidebar { self.sidebar_width } else { 0. } - 12.;
        let narrow_list = width < 410.;
        if self.overview.hidden != hidden || self.overview.narrow_list != narrow_list {
            self.overview.hidden = hidden;
            self.overview.narrow_list = narrow_list;
            self.monitor_active();
            cx.notify();
        }
        let before = self.overview.checks.len();
        self.overview.checks.retain(|_, c| c.at.elapsed().as_secs() < 60);
        if self.overview.batch.as_ref().is_some_and(|t| t.is_finished()) {
            self.overview.batch = None;
            cx.notify();
        }
        if !hidden && (before != self.overview.checks.len() || self.metrics.expire()) {
            cx.notify();
        }
    }

    fn check_hosts(&mut self, cx: &App) {
        if self.overview.batch.is_some() || !self.overview_running() {
            return;
        }
        let targets: Vec<_> = self.matching(cx).into_iter()
            .filter(|s| direct(s) && (!self.overview.pinned_only || self.is_favorite(s)))
            .map(|s| (s.id.clone(), s.host.clone(), s.port)).collect();
        let tx = self.tx.clone();
        self.overview.batch = Some(self.runtime.spawn(async move {
            stream::iter(targets).for_each_concurrent(6, |(id, host, port)| {
                let tx = tx.clone();
                async move {
                    let start = Instant::now();
                    let result = tokio::time::timeout(Duration::from_secs(3),
                        tokio::net::TcpStream::connect((host.as_str(), port))).await;
                    let ms = matches!(result, Ok(Ok(_))).then(|| start.elapsed().as_millis() as u64);
                    drop(result);
                    let _ = tx.send(Message::Reachability(Check {
                        id, host, port, ms, at: Instant::now(),
                    })).await;
                }
            }).await;
        }));
    }

    fn is_favorite(&self, s: &Server) -> bool {
        self.options.value["overviewPins"].as_array()
            .is_some_and(|pins| pins.iter().any(|v| v.as_str() == Some(s.id.as_str())))
    }

    fn toggle_favorite(&mut self, id: &str) {
        let mut pins = self.options.value["overviewPins"].as_array().cloned().unwrap_or_default();
        let old = pins.len();
        pins.retain(|v| v.as_str() != Some(id));
        if pins.len() == old {
            pins.push(id.into());
        }
        self.options.value["overviewPins"] = pins.into();
        self.save();
    }

    fn dashboard_status(&self, s: &Server) -> (String, Rgba) {
        let ms = self.tr("мс", "ms");
        let check = self.overview.result(s);
        if self.live_slot(s).is_some() {
            let label = check.and_then(|c| c.ms).map_or_else(|| "SSH".into(), |n| format!("SSH · {n} {ms}"));
            return (label, self.c("green"));
        }
        match check.map(|c| c.ms) {
            Some(Some(n)) => (format!("TCP · {n} {ms}"), self.c("green")),
            Some(None) => (self.tr("Нет ответа", "No reply").into(), self.c("red")),
            None => (self.tr("Не проверен", "Unchecked").into(), self.c("text-3")),
        }
    }

    fn overview_stats(&self, servers: &[&Server]) -> (usize, usize, String) {
        let (mut online, mut down, mut total, mut count) = (0, 0, 0u64, 0);
        for s in servers {
            let check = self.overview.result(s);
            if let Some(ms) = check.and_then(|r| r.ms) {
                total += ms;
                count += 1;
            }
            if self.live_slot(s).is_some() || check.is_some_and(|r| r.ms.is_some()) {
                online += 1;
            } else if check.is_some() {
                down += 1;
            }
        }
        let avg = if let Some(ms) = total.checked_div(count) {
            format!("{} {}", ms, self.tr("мс", "ms"))
        } else {
            "—".into()
        };
        (online, down, avg)
    }

    fn overview_summary(&self, servers: &[&Server], width: f32) -> Div {
        let (online, down, avg) = self.overview_stats(servers);
        let items = [
            ("server", "text-2", self.tr("Серверы", "Servers"), servers.len().to_string()),
            ("check", "green", self.tr("Онлайн", "Online"), online.to_string()),
            ("alert", "red", self.tr("Нет ответа", "No reply"), down.to_string()),
            ("activity", "primary", self.tr("Средний TCP", "Avg TCP"), avg),
        ];
        let mut bar = row().w_full().py(px(14.)).flex_shrink_0()
            .bg(self.c("elevated")).rounded(px(11.)).border_1().border_color(self.c("border"));
        for (index, (symbol, color, label, value)) in items.into_iter().enumerate() {
            let tint = self.c(color);
            bar = bar.child(row().flex_1().min_w_0().gap(px(11.)).px(px(if width > 650. {16.} else {6.}))
                .when(index != 0, |r| r.border_l_1().border_color(self.c("border")))
                .when(width > 730., |r| r.child(row().justify_center().size(px(34.)).rounded(px(9.))
                    .bg(Hsla::from(tint).opacity(0.11)).child(icon(symbol).size(px(18.)).text_color(tint))))
                .child(div().min_w_0().child(div().text_color(self.c("text-2")).text_size(px(12.)).truncate().child(label))
                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).truncate().child(value))));
        }
        bar
    }

    fn overview_identity(&self, s: &Server) -> Div {
        let color = self.server_color(s).unwrap_or_else(|| self.c("primary"));
        row().flex_1().min_w_0().gap(px(10.))
            .child(row().justify_center().size(px(34.)).flex_shrink_0().rounded(px(9.))
                .bg(Hsla::from(color).opacity(0.12)).child(icon("server").text_color(color)))
            .child(div().min_w_0().flex_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(s.name.clone()))
                .child(div().text_size(px(12.)).text_color(self.c("text-2")).truncate()
                    .child(format!("{}:{}", s.host, s.port))))
    }

    fn open_overview_server(&mut self, server: &str, w: &mut Window, cx: &mut Context<Self>) {
        let live = self.core.store.get(server).and_then(|s| self.live_slot(&s)).map(|i| self.tabs[i].id);
        if let Some(id) = live.or_else(|| self.preferred_tab(server)) {
            self.switch_to_server_tab(id, w, cx);
        } else if let Some(profile) = self.core.store.get(server) {
            self.connect(Some(profile), None, w, cx);
        }
    }

    fn overview_actions(&self, s: &Server, compact: bool, cx: &mut Context<Self>) -> Div {
        let server = s.id.clone();
        let edit = s.id.clone();
        let pin = s.id.clone();
        let live = self.live_slot(s).map(|i| self.tabs[i].id);
        let mut bar = row().gap(px(2.)).flex_shrink_0()
            .child(self.btn(format!("ssh-{server}"), "terminal",
                if compact { "" } else { self.tr("Терминал", "Terminal") }, cx, move |v, w, cx| {
                    v.open_overview_server(&server, w, cx);
                }));
        if let Some(id) = live {
            bar = bar.child(self.btn(format!("files-{id}"), "folder",
                if compact { "" } else { self.tr("Файлы", "Files") }, cx, move |v, w, cx| {
                    v.select(Some(id), w, cx);
                    if v.files.is_none() {
                        v.show_files();
                    }
                }));
        }
        bar.child(div().flex_1())
            .child(self.btn(format!("pin-{pin}"), "pin", "", cx,
                move |v, _, _| v.toggle_favorite(&pin))
                .when(self.is_favorite(s), |r| r.bg(self.c("active"))))
            .child(self.btn(format!("configure-{edit}"), "more", "", cx, move |v, w, cx| {
                if let Some(profile) = v.core.store.get(&edit) {
                    v.dialog(Kind::Edit(Box::new(profile)), w, cx);
                }
            }))
    }

    fn usage_bar(&self, label: &'static str, metric: Option<(String, f32)>) -> Div {
        let (text, share) = metric.unwrap_or_else(|| ("—".into(), 0.));
        let tint = self.c(if share >= 0.9 { "red" } else if share >= 0.8 { "amber" } else { "green" });
        div().min_w_0().flex_1()
            .child(row().gap(px(5.)).text_size(px(11.))
                .child(div().text_color(self.c("text-2")).child(label))
                .child(div().flex_1().truncate().text_right().child(text)))
            .child(div().mt(px(5.)).h(px(4.)).w_full().rounded_full().bg(self.c("control-border"))
                .child(div().h_full().rounded_full().bg(tint).w(relative(share))))
    }

    fn overview_card(&self, s: &Server, cx: &mut Context<Self>) -> Div {
        let (label, color) = self.dashboard_status(s);
        let live = self.live_slot(s);
        let info = live
            .filter(|_| self.overview_running())
            .and_then(|i| self.metrics.summary(self.tabs[i].id, self.english, self.overview.hour));
        let mut card = div().flex_1().min_w_0().rounded(px(11.)).border_1()
            .border_color(self.c("border")).bg(self.c("elevated"))
            .child(row().px(px(14.)).py(px(10.)).gap(px(7.)).child(self.overview_identity(s))
                .child(div().rounded_full().size(px(6.)).bg(color))
                .child(div().text_size(px(12.)).text_color(color).child(label)));
        if let Some(d) = info {
            let range = if self.overview.hour {
                self.tr("Пики за час", "Hourly peaks")
            } else {
                self.tr("За минуту", "Last minute")
            };
            card = card.child(div().px(px(14.)).h(px(129.))
                .child(row().justify_between().text_size(px(12.))
                    .child(format!("CPU   {}", d.cpu))
                    .child(div().text_color(self.c("text-3")).child(range)))
                .child(spark(d.graph, self.c("green")))
                .child(row().gap(px(14.)).child(self.usage_bar("RAM", d.memory))
                    .child(self.usage_bar(self.tr("Диск", "Disk"), d.disk)))
                .child(row().mt(px(7.)).gap(px(6.)).text_size(px(11.)).text_color(self.c("text-2"))
                    .child(div().flex_1().truncate().child(d.network))
                    .child(div().truncate().child(d.uptime))));
        } else {
            let hint = if !self.overview_running() {
                self.tr("Опрос приостановлен", "Monitoring paused")
            } else if s.resource_monitoring == ResourceMonitoring::Off {
                self.tr("Опрос выключен в профиле", "Disabled in profile")
            } else if live.is_some() {
                self.tr("Нет свежих данных Linux", "No recent Linux metrics")
            } else if s.jump_host.is_some() {
                self.tr("Подключение через SSH-шлюз", "Connect via SSH jump host")
            } else {
                self.tr("Откройте SSH для просмотра нагрузки", "Open SSH to view resource usage")
            };
            card = card.child(div().h(px(129.)).px(px(12.)).flex().flex_col()
                .justify_center().items_center().gap(px(9.)).text_size(px(12.)).text_color(self.c("text-2"))
                .child(icon("activity").size(px(24.)).text_color(self.c("text-3")))
                .child(div().text_center().child(hint))
                .child(div().text_color(self.c("text-3")).truncate().child(s.group.clone())));
        }
        card.child(self.overview_actions(s, false, cx).border_t_1()
            .border_color(self.c("border")).px(px(6.)).py(px(5.)))
    }

    fn overview_table_row(&self, s: &Server, width: f32, cx: &mut Context<Self>) -> Div {
        let (label, color) = self.dashboard_status(s);
        let info = self.live_slot(s)
            .filter(|_| self.overview_running())
            .and_then(|i| self.metrics.summary(self.tabs[i].id, self.english, false));
        let dash = || "—".to_owned();
        let mut content = row().h(px(58.)).gap(px(10.)).px(px(10.)).border_b_1()
            .border_color(self.c("border")).child(self.overview_identity(s))
            .child(div().w(px(100.)).truncate().text_color(color).child(label));
        for (k, val) in [
            (0, info.as_ref().map(|d| d.cpu.clone())),
            (1, info.as_ref().and_then(|d| d.memory.as_ref().map(|m| m.0.clone()))),
            (2, info.as_ref().and_then(|d| d.disk.as_ref().map(|m| m.0.clone()))),
            (3, info.as_ref().map(|d| d.uptime.clone())),
        ] {
            if width >= [560., 670., 770., 895.][k] {
                content = content.child(div().w(px(if k == 0 { 45. } else { 99. }))
                    .text_size(px(12.)).truncate().child(val.unwrap_or_else(dash)));
            }
        }
        content.child(self.overview_actions(s, true, cx).w(px(120.)))
    }

    fn storage_card(&self, p: &buckets::Profile, cx: &mut Context<Self>) -> Div {
        let open = p.clone();
        let edit = p.clone();
        let color = self.c("primary");
        let hover = self.c("hover");
        row().flex_1().min_w_0().rounded(px(11.)).border_1()
            .border_color(self.c("border")).bg(self.c("elevated")).pr(px(10.))
            .child(row().id(SharedString::from(format!("overview-s3-{}", p.id))).flex_1().min_w_0()
                .gap(px(10.)).px(px(14.)).py(px(10.)).rounded(px(10.))
                .cursor_pointer().hover(move |r| r.bg(hover))
                .child(row().justify_center().size(px(34.)).flex_shrink_0().rounded(px(9.))
                    .bg(Hsla::from(color).opacity(0.12)).child(icon("globe").text_color(color)))
                .child(div().min_w_0().flex_1()
                    .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(p.name.clone()))
                    .child(div().text_size(px(12.)).text_color(self.c("text-2")).truncate()
                        .child(p.label())))
                .on_click(cx.listener(move |v, _: &ClickEvent, w, cx| {
                    v.open_bucket(open.clone(), false, w, cx);
                    cx.notify()
                })))
            .child(self.btn(format!("overview-edit-s3-{}", p.id), "more", "", cx,
                move |v, w, cx| v.s3_form(edit.clone(), w, cx)))
    }

    pub(super) fn overview_page(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let narrow = width < 700.;
        let view = self.options.text("overviewView");
        let list = view == "list" || width < 410.;
        let table = view == "table" && width >= 560.;
        let paused = self.options.boolean("overviewPaused");
        let mut modes = row().gap(px(2.)).rounded(px(8.)).p(px(3.)).bg(self.c("hover"));
        for (key, label) in [
            ("cards", self.tr("Карточки", "Cards")),
            ("table", self.tr("Таблица", "Table")),
            ("list", self.tr("Список", "List")),
        ] {
            modes = modes.child(self.btn(format!("view-{key}"), "", label, cx, move |v, _, _| {
                v.options.value["overviewView"] = key.into();
                v.save();
                v.monitor_active();
            }).text_size(px(12.)).when(view == key, |r| r.bg(self.c("elevated"))));
        }
        let mut page = div().size_full().flex().flex_col().gap(px(14.))
            .px(px(if narrow { 10. } else { 22. })).pt(px(18.)).pb(px(10.))
            .child(row().flex_shrink_0().gap(px(8.))
                .child(div().flex_1().min_w_0().truncate().text_size(px(21.)).font_weight(FontWeight::SEMIBOLD)
                    .child(self.tr("Серверы", "Servers")))
                .child(self.btn("home-s3", "globe", "S3", cx, |v, w, cx| v.show_s3(w, cx))
                    .border_1().border_color(self.c("control-border")))
                .child(self.btn("home-add", "plus", if narrow { "" } else { self.tr("Добавить сервер", "Add server") },
                    cx, |v, w, cx| v.dialog(Kind::Edit(Box::default()), w, cx))
                    .bg(self.c("elevated")).border_1().border_color(self.c("control-border"))));
        if list {
            return page.child(modes).child(self.server_list(false, cx));
        }
        let mut servers = self.matching(cx);
        if self.overview.pinned_only {
            servers.retain(|s| self.is_favorite(s));
        }
        servers.sort_by_key(|s| !self.is_favorite(s));
        let checking = self.overview.batch.is_some();
        let mut tools = row().flex_shrink_0().gap(px(5.))
            .child(self.btn("overview-pins", "pin", "", cx, |v, _, _| {
                v.overview.pinned_only = !v.overview.pinned_only;
            }).when(self.overview.pinned_only, |r| r.bg(self.c("active"))))
            .child(self.btn("overview-pause", "", if paused { self.tr("Продолжить", "Resume") }
                else { self.tr("Пауза", "Pause") }, cx, |v, _, _| {
                    v.options.value["overviewPaused"] = (!v.options.boolean("overviewPaused")).into();
                    v.save();
                    v.monitor_active();
                }));
        if !paused {
            let check = if checking { "TCP…" } else if narrow { "TCP" }
                else { self.tr("Проверить TCP", "Check TCP") };
            tools = tools.child(self.btn("overview-check", "refresh", check, cx, |v, _, cx| v.check_hosts(cx)));
        }
        if !table && !narrow {
            tools = tools.child(self.btn("overview-range", "activity", if self.overview.hour {
                self.tr("1 ч", "1 h")
            } else { self.tr("1 мин", "1 min") }, cx, |v, _, _| v.overview.hour = !v.overview.hour));
        }
        page = page.child(self.overview_summary(&servers, width));
        if narrow {
            page = page.child(tools).child(modes);
        } else {
            page = page.child(row().justify_between().flex_shrink_0().child(tools).child(modes));
        }
        let mut scroll = div().id("overview-scroll").min_h_0().flex_1().overflow_y_scroll();
        let cols = ((width - 32.) / 316.).floor().clamp(1., 4.) as usize;
        if table {
            let mut header = row().gap(px(10.)).px(px(10.)).h(px(32.)).text_color(self.c("text-2"))
                .text_size(px(12.)).child(div().flex_1().child(self.tr("Сервер", "Server")))
                .child(div().w(px(100.)).child(self.tr("Состояние", "Status")));
            for (k, name) in ["CPU", "RAM", self.tr("Диск", "Disk"), self.tr("Аптайм", "Uptime")].into_iter().enumerate() {
                if width >= [560., 670., 770., 895.][k] {
                    header = header.child(div().w(px(if k == 0 { 45. } else { 99. })).child(name));
                }
            }
            scroll = scroll.child(header.child(div().w(px(120.))));
            for s in &servers {
                scroll = scroll.child(self.overview_table_row(s, width, cx));
            }
        } else {
            for batch in servers.chunks(cols) {
                let mut line = row().w_full().gap(px(13.)).pb(px(13.));
                for s in batch {
                    line = line.child(self.overview_card(s, cx));
                }
                for _ in batch.len()..cols {
                    line = line.child(div().flex_1());
                }
                scroll = scroll.child(line);
            }
        }
        if servers.is_empty() && self.overview.pinned_only {
            scroll = scroll.child(div().p_4().text_color(self.c("text-2"))
                .child(self.tr("Нет закреплённых серверов", "No pinned servers")));
        }
        let query = self.filter.read(cx).value().to_lowercase();
        let storage: Vec<_> = self.buckets.iter()
            .filter(|p| !self.overview.pinned_only && p.matches(&query)).collect();
        if !storage.is_empty() {
            scroll = scroll.child(div().pt(px(10.)).pb(px(10.)).text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD).child(self.tr("Хранилища S3", "S3 storage")));
        }
        for batch in storage.chunks(cols) {
            let mut line = row().w_full().gap(px(13.)).pb(px(13.));
            for p in batch {
                line = line.child(self.storage_card(p, cx));
            }
            for _ in batch.len()..cols {
                line = line.child(div().flex_1());
            }
            scroll = scroll.child(line);
        }
        page.child(scroll)
    }
}

fn spark(runs: Vec<Vec<(f64, f64)>>, color: Rgba) -> Div {
    div().h(px(48.)).w_full().py(px(6.)).overflow_hidden().child(canvas(
        |_, _, _| {},
        move |bounds, _, w, _| {
            let pos = |x: f64, y: f64| bounds.origin + point(
                bounds.size.width * (x as f32 / 60.),
                bounds.size.height * (y as f32 / 16.),
            );
            for mut run in runs {
                if run.len() == 1 {
                    let (x, y) = run[0];
                    run.insert(0, ((x - 0.6).max(0.), y));
                }
                if run.is_empty() {
                    continue;
                }
                let mut fill = PathBuilder::fill();
                let mut line = PathBuilder::stroke(px(1.5));
                fill.move_to(pos(run[0].0, 16.));
                line.move_to(pos(run[0].0, run[0].1));
                fill.line_to(pos(run[0].0, run[0].1));
                for &(x, y) in &run[1..] {
                    fill.line_to(pos(x, y));
                    line.line_to(pos(x, y));
                }
                fill.line_to(pos(run[run.len()-1].0, 16.));
                fill.close();
                if let Ok(path) = fill.build() {
                    w.paint_path(path, Hsla::from(color).opacity(0.15));
                }
                if let Ok(path) = line.build() {
                    w.paint_path(path, color);
                }
            }
        },
    ).size_full())
}

#[cfg(test)]
mod tests {
    use super::{Check, Duration, Instant, Overview, ResourceMonitoring, Server, direct};

    #[test]
    fn tcp_checks_respect_disabled_monitoring_and_jump_hosts() {
        let mut s = Server::default();
        assert!(direct(&s));
        s.jump_host = Some("bastion".into());
        assert!(!direct(&s));
        s.jump_host = None;
        s.resource_monitoring = ResourceMonitoring::Off;
        assert!(!direct(&s));
    }

    #[test]
    fn a_result_is_bound_to_the_endpoint_and_expires() {
        let mut state = Overview::default();
        let mut s = Server { host: "example.test".into(), ..Default::default() };
        state.receive(Check { id: s.id.clone(), host: s.host.clone(), port: s.port,
            at: Instant::now(), ms: Some(12) });
        assert_eq!(state.result(&s).unwrap().ms, Some(12));
        s.port += 1;
        assert!(state.result(&s).is_none());
        s.port -= 1;
        state.checks.get_mut(&s.id).unwrap().at -= Duration::from_secs(61);
        assert!(state.result(&s).is_none());
    }
}
