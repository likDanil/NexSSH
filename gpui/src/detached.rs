//! Independent GPUI windows. Sessions and the runtime still belong to the main client.
use super::*;
use crate::transfers::{Endpoint, File, Progress, Route};
use gpui::prelude::*;
use layout::{icon, row};
use object_store::path::Path as Key;
use std::{cell::RefCell, collections::HashMap, sync::atomic::Ordering};

thread_local! {
    static TARGETS: RefCell<HashMap<usize, Sender<Event>>> = RefCell::new(HashMap::new());
    static CLIP: RefCell<Option<(usize, File)>> = const { RefCell::new(None) };
}

struct Report {
    name: String,
    from: String,
    to: String,
    size: u64,
    progress: Arc<Progress>,
    result: Arc<std::sync::atomic::AtomicU8>,
}

thread_local! {
    static REPORTS: RefCell<VecDeque<Report>> = const { RefCell::new(VecDeque::new()) };
}

pub(crate) fn remote_transfers() -> Vec<serde_json::Value> {
    REPORTS.with(|reports| reports.borrow().iter().map(|r| {
        let state = match r.result.load(Ordering::Acquire) {
            1 => "done",
            2 => "failed",
            _ => "running",
        };
        serde_json::json!({"name":r.name,"from":r.from,"to":r.to,"size":r.size,
            "sent":r.progress.sent.load(Ordering::Relaxed),"status":state})
    }).collect())
}

#[derive(serde::Serialize)]
pub(crate) struct Item {
    name: String,
    path: String,
    folder: bool,
    file: bool,
    size: u64,
    modified: Option<u64>,
}

enum Event {
    Listed(anyhow::Result<(String, Vec<Item>)>),
    Hover(bool),
    Drop(File),
    Done(anyhow::Result<()>),
}

struct Browser {
    owner: WeakEntity<Client>,
    parent: AnyWindowHandle,
    tab: SessionId,
    handle: usize,
    core: Arc<Core>,
    runtime: tokio::runtime::Handle,
    endpoint: Endpoint,
    title: String,
    path: String,
    items: Vec<Item>,
    selected: Option<usize>,
    tx: Sender<Event>,
    loading: bool,
    hovering: bool,
    pinned: bool,
    en: bool,
    colors: HashMap<&'static str, Rgba>,
    pending: Option<File>,
    route: Route,
    job: Option<(Arc<Progress>, std::time::Instant)>,
    notice: String,
    failed: bool,
}

impl Drop for Browser {
    fn drop(&mut self) {
        TARGETS.with(|t| { t.borrow_mut().remove(&self.handle); });
        CLIP.with(|slot| {
            if slot.borrow().as_ref().is_some_and(|(h, _)| *h == self.handle) {
                slot.replace(None);
            }
        });
    }
}

impl Client {
    pub(super) fn detach_files(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.current() else { return };
        let (Some(profile), Some(files)) = (&tab.server, &self.files) else { return };
        let endpoint = Endpoint::Ssh {
            id: tab.id, host: profile.host.clone(), user: profile.user.clone(), port: profile.port,
            direct: profile.jump_host.is_none() && !profile.agent_interactive_ssh && !tab.interactive_agent,
        };
        self.open_files_window(endpoint, files.path.clone(), w, cx);
    }

    pub(super) fn open_files_window(&mut self, endpoint: Endpoint, path: String,
                                    w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.current() else { return };
        let title = tab.title.clone();
        let caption = format!("NexSSH Files · {title}");
        let colors = ["frame", "surface", "text", "text-2", "text-3", "elevated", "hover", "active",
                      "green", "red", "border", "control-border", "input"]
            .into_iter().map(|key| (key, self.c(key))).collect();
        let (tx, rx) = async_channel::unbounded();
        let mut browser = Browser {
            owner: cx.weak_entity(), parent: w.window_handle(), tab: tab.id, handle: 0,
            core: self.core.clone(), runtime: self.runtime.handle().clone(), endpoint,
            title, path, items: vec![], selected: None, tx,
            loading: false, hovering: false, pinned: false, en: self.english, colors, pending: None,
            route: Route::Auto, job: None, notice: String::new(), failed: false,
        };
        let mut bounds = Bounds::centered(None, size(px(650.), px(494.)), cx);
        let shift = TARGETS.with(|t| (t.borrow().len() % 4) as f32) * 28.;
        bounds.origin.x += px(shift);
        bounds.origin.y += px(shift);
        let result = cx.open_window(WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(caption.into()),
                appears_transparent: cfg!(windows),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(470.), px(370.))),
            ..Default::default()
        }, move |w, cx| {
            let view = cx.new(|cx: &mut Context<Browser>| {
                #[cfg(windows)]
                if let Some(hwnd) = window_frame::handle(w) {
                    window_frame::install_caption(hwnd);
                    browser.handle = hwnd.0 as usize;
                }
                #[cfg(not(windows))]
                { browser.handle = cx.entity_id().as_u64() as usize; }
                TARGETS.with(|t| { t.borrow_mut().insert(browser.handle, browser.tx.clone()); });
                let weak = cx.weak_entity();
                w.on_window_should_close(cx, move |_, cx| {
                    weak.update(cx, |v, cx| v.can_close(cx)).unwrap_or(true)
                });
                browser.list(browser.path.clone());
                cx.spawn_in(w, async move |view, cx| {
                    loop {
                        Timer::after(Duration::from_millis(120)).await;
                        if view.update_in(cx, |v, w, cx| {
                            if v.owner.upgrade().is_none() {
                                w.remove_window();
                                return;
                            }
                            while let Ok(event) = rx.try_recv() {
                                v.receive(event);
                                cx.notify();
                            }
                            if v.job.is_some() { cx.notify(); }
                        }).is_err() { break; }
                    }
                }).detach();
                browser
            });
            cx.new(|cx| Root::new(view, w, cx))
        });
        if let Err(error) = result { self.notice = error.to_string(); }
    }
}

pub(crate) async fn list(core: &Core, endpoint: Endpoint, folder: String) -> anyhow::Result<(String, Vec<Item>)> {
    match endpoint {
        Endpoint::Ssh { id, .. } => {
            let ssh = core.sessions.sftp(id).await?;
            let path = ssh.resolve(&folder).await?;
            let rows = ssh.list(&path).await?.into_iter().map(|e| Item {
                path: sftp::join(&path, &e.name), folder: files::directory(&e),
                file: e.kind == sftp::EntryKind::File, name: e.name,
                size: e.size, modified: e.modified,
            }).collect();
            Ok((path, rows))
        }
        Endpoint::Bucket { store, root, .. } => {
            let path = Key::parse(&folder)?;
            anyhow::ensure!(path.prefix_matches(&root), "Outside S3 prefix");
            let rows = buckets::list(store.as_ref(), &path).await?.into_iter().map(|e| Item {
                name: e.key.filename().unwrap_or("").to_owned(),
                path: e.key.to_string(), folder: e.meta.is_none(), file: e.meta.is_some(),
                size: e.meta.as_ref().map_or(0, |m| m.size),
                modified: e.meta.map(|m| m.last_modified.timestamp().max(0) as u64),
            }).collect();
            Ok((folder, rows))
        }
    }
}

impl Browser {
    fn tr(&self, ru: &'static str, en: &'static str) -> &'static str {
        if self.en { en } else { ru }
    }

    fn list(&mut self, path: String) {
        if self.loading || self.pending.is_some() { return; }
        self.loading = true;
        let (tx, endpoint, core) = (self.tx.clone(), self.endpoint.clone(), self.core.clone());
        self.runtime.spawn(async move {
            let _ = tx.send(Event::Listed(list(&core, endpoint, path).await)).await;
        });
    }

    fn up(&mut self) {
        let up = match &self.endpoint {
            Endpoint::Ssh { .. } => sftp::join(&self.path, ".."),
            Endpoint::Bucket { root, .. } => {
                if self.path == root.as_ref() { return; }
                self.path.rsplit_once('/').map_or("", |p| p.0).to_string()
            }
        };
        self.list(up);
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::Listed(result) => {
                self.loading = false;
                match result {
                    Ok((path, items)) => {
                        if path != self.path {
                            self.path = path;
                        }
                        self.items = items;
                        self.selected = None;
                    }
                    Err(e) => { self.failed = true; self.notice = e.to_string(); }
                }
            }
            Event::Hover(active) => self.hovering = active,
            Event::Drop(file) if !self.loading && self.pending.is_none() => {
                self.notice.clear();
                self.failed = false;
                if !self.endpoint.writable() {
                    self.failed = true;
                    self.notice = self.tr("Только чтение", "Read only").into();
                } else if self.items.iter().any(|item| item.name == file.name) {
                    self.failed = true;
                    self.notice = self.tr("Такое имя уже занято", "Name already in use").into();
                } else {
                    self.route = if file.endpoint.can_send(&self.endpoint) { Route::Auto } else { Route::Relay };
                    self.pending = Some(file);
                }
            }
            Event::Drop(_) => {}
            Event::Done(result) => {
                let relay = self.job.take().is_some_and(|(p, _)| p.relay.load(Ordering::Relaxed));
                self.pending = None;
                self.failed = result.is_err();
                self.notice = match result {
                    Ok(()) if relay => self.tr("Скопировано через ПК", "Copied via PC").into(),
                    Ok(()) => self.tr("Скопировано напрямую · SHA-256 проверена", "Direct copy · SHA-256 verified").into(),
                    Err(error) => error.to_string(),
                };
                self.list(self.path.clone());
            }
        }
    }

    fn start(&mut self) {
        if self.job.is_some() { return; }
        let Some(file) = self.pending.clone() else { return };
        let (tx, dest, core) = (self.tx.clone(), self.endpoint.clone(), self.core.clone());
        let path = self.path.clone();
        let route = self.route;
        let progress = Arc::new(Progress::default());
        let state = Arc::new(std::sync::atomic::AtomicU8::new(0));
        REPORTS.with(|reports| {
            let mut queue = reports.borrow_mut();
            queue.push_front(Report { name:file.name.clone(), from:file.title.clone(), to:self.title.clone(),
                size:file.size, progress:progress.clone(), result:state.clone() });
            queue.truncate(16);
        });
        self.job = Some((progress.clone(), std::time::Instant::now()));
        self.runtime.spawn(async move {
            let result = file.copy(&core, &dest, &path, route, &progress).await;
            state.store(if result.is_ok() { 1 } else { 2 }, Ordering::Release);
            let _ = tx.send(Event::Done(result)).await;
        });
    }

    fn file(&self, i: usize) -> Option<File> {
        let row = self.items.get(i)?;
        row.file.then(|| File { title: self.title.clone(), endpoint: self.endpoint.clone(),
            name: row.name.clone(), path: row.path.clone(), size: row.size })
    }

    fn copy(&mut self) {
        if let Some(file) = self.selected.and_then(|i| self.file(i)) {
            self.notice = self.tr("Вставьте файл в другом окне", "Paste the file in another window").into();
            self.failed = false;
            CLIP.with(|slot| slot.replace(Some((self.handle, file))));
        }
    }

    fn paste(&mut self) {
        let file = CLIP.with(|slot| slot.borrow().as_ref().map(|(_, f)| f.clone()));
        if let Some(f) = file {
            self.receive(Event::Drop(f));
        } else {
            self.failed = true;
            self.notice = self.tr("Сначала скопируйте файл", "Copy a file first").into();
        }
    }

    fn dock(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.job.is_some() { return; }
        let (id, path) = (self.tab, self.path.clone());
        let owner = self.owner.clone();
        let result = self.parent.update(cx, move |_, w, cx| {
            owner.update(cx, |v, cx| {
                if !v.tabs.iter().any(|t| t.id == id) { return false; }
                v.select(Some(id), w, cx);
                if v.current().is_some_and(|t| t.bucket.is_some()) {
                    if let Ok(key) = Key::parse(&path) { v.s3_list(key, w, cx); }
                } else {
                    v.list_files(path, None);
                }
                #[cfg(windows)]
                window_frame::activate(w, v.tray_available);
                #[cfg(not(windows))]
                w.activate_window();
                cx.notify();
                true
            }).unwrap_or(false)
        });
        if result.unwrap_or(false) { w.remove_window(); }
        else { self.failed = true; self.notice = self.tr("Вкладка закрыта", "Tab closed").into(); }
    }

    #[cfg(windows)]
    fn begin_drag(&self, i: usize, cx: &mut Context<Self>) {
        use windows::Win32::{Foundation::POINT, UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_ESCAPE},
            WindowsAndMessaging::{GetCursorPos, WindowFromPoint},
        }};
        let Some(file) = self.file(i) else { return };
        let mut origin = POINT::default();
        if unsafe { GetCursorPos(&mut origin) }.is_err() { return; }
        let source = self.handle;
        cx.spawn(async move |view, _cx| {
            let mut hovering: Option<(usize, Sender<Event>)> = None;
            loop {
                Timer::after(Duration::from_millis(16)).await;
                let mut p = POINT::default();
                if view.upgrade().is_none()
                    || unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0
                    || unsafe { GetCursorPos(&mut p) }.is_err()
                {
                    break;
                }
                let dest = unsafe { WindowFromPoint(p) }.0 as usize;
                if hovering.as_ref().is_some_and(|(id, _)| *id != dest)
                    && let Some((_, tx)) = hovering.take()
                {
                    let _ = tx.try_send(Event::Hover(false));
                }
                if dest != source && hovering.is_none()
                    && (p.x - origin.x).abs().max((p.y - origin.y).abs()) >= 5
                    && let Some(target) = TARGETS.with(|t| t.borrow().get(&dest).cloned())
                {
                    let _ = target.try_send(Event::Hover(true));
                    hovering = Some((dest, target));
                }
                if unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } >= 0 {
                    if let Some((_, target)) = &hovering {
                        let _ = target.try_send(Event::Drop(file));
                    }
                    break;
                }
            }
            if let Some((_, target)) = hovering {
                let _ = target.try_send(Event::Hover(false));
            }
        }).detach();
    }

    #[cfg(windows)]
    fn toggle_pin(&mut self, w: &Window) {
        use windows::Win32::UI::WindowsAndMessaging::*;
        if let Some(hwnd) = window_frame::handle(w) {
            let pos = if self.pinned { HWND_NOTOPMOST } else { HWND_TOPMOST };
            if unsafe { SetWindowPos(hwnd, Some(pos), 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) }.is_ok() {
                self.pinned = !self.pinned;
            }
        }
    }
}

fn bytes(size: u64) -> String {
    let mut v = size as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if v < 1024. { return if unit == "B" { format!("{size} B") } else { format!("{v:.1} {unit}") }; }
        v /= 1024.;
    }
    format!("{v:.1} PB")
}

impl Browser {
    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.job.is_none() {
            return true;
        }
        self.notice = self.tr("Дождитесь окончания передачи", "Wait for the transfer to finish").into();
        cx.notify();
        false
    }

    #[cfg(windows)]
    fn caption_buttons(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        let zoom = if w.is_maximized() { "winRestore" } else { "winMax" };
        let mut buttons = row().flex_shrink_0();
        for symbol in ["winMin", zoom, "winClose"] {
            let close = symbol == "winClose";
            let hover = if close { rgb(0xc42b1c) } else { self.colors["hover"] };
            buttons = buttons.child(
                row().id(symbol).w(px(46.)).h_full().justify_center().cursor_pointer()
                    .when(close && !w.is_maximized(), |d| d.rounded_tr(px(window_frame::FILE_RADIUS as f32 - 1.)))
                    .hover(move |s| s.bg(hover))
                    .child(icon(symbol).text_color(self.colors["text-2"]))
                    .on_click(cx.listener(move |v, _, w, cx| {
                        match symbol {
                            "winMin" => w.minimize_window(),
                            "winClose" => {
                                if v.can_close(cx) {
                                    w.remove_window();
                                }
                            }
                            _ => Client::toggle_maximize(w),
                        }
                    })),
            );
        }
        buttons.h_full()
    }

    fn button(&self, id: &'static str, symbol: &'static str, text: &'static str,
              cx: &mut Context<Self>, f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static)
              -> Stateful<Div> {
        let hover = self.colors["hover"];
        row().id(id).h(px(30.)).px(px(9.)).gap(px(6.)).rounded(px(7.)).cursor_pointer()
            .text_size(px(12.)).flex_shrink_0().hover(move |s| s.bg(hover))
            .when(!symbol.is_empty(), |d| d.child(icon(symbol).size(px(15.)).text_color(self.colors["text-2"])))
            .when(!text.is_empty(), |d| d.child(text))
            .on_click(cx.listener(move |v, _, w, cx| { f(v, w, cx); cx.notify(); }))
    }

    fn transfer_panel(&self, file: &File, cx: &mut Context<Self>) -> Div {
        let c = &self.colors;
        let mut card = div().flex_shrink_0().mx(px(14.)).mb(px(12.)).p(px(13.))
            .bg(c["elevated"]).rounded(px(10.)).border_1().border_color(c["control-border"])
            .child(row().gap(px(9.)).child(icon("forward").text_color(c["green"]))
                .child(div().min_w_0().flex_1().font_weight(FontWeight::SEMIBOLD).truncate()
                    .child(format!("{}   →   {}", file.title, self.title)))
                .child(div().text_size(px(12.)).text_color(c["text-2"]).child(bytes(file.size))))
            .child(div().mt(px(6.)).text_size(px(12.)).text_color(c["text-2"]).truncate()
                .child(format!("{}  →  {}", file.path, if self.path.is_empty() { "/" } else { &self.path })));
        if let Some((progress, started)) = &self.job {
            if !self.notice.is_empty() {
                card = card.child(div().text_size(px(12.)).text_color(c["text-2"])
                    .child(self.notice.clone()));
            }
            let sent = progress.sent.load(Ordering::Relaxed);
            let rate = sent as f64 / started.elapsed().as_secs_f64().max(0.1);
            let route = if self.route == Route::Relay || progress.relay.load(Ordering::Relaxed) { self.tr("Через ПК", "Via PC") }
                else if sent == 0 { self.tr("Проверка SSH", "Checking SSH") }
                else { self.tr("Напрямую", "Direct") };
            let fraction = (sent as f32 / file.size.max(1) as f32).min(1.);
            return card.child(div().mt(px(12.)).h(px(5.)).rounded_full().bg(c["control-border"])
                .child(div().h_full().w(relative(fraction)).rounded_full().bg(c["green"])))
                .child(div().mt(px(6.)).text_size(px(12.)).child(format!(
                    "{route}   ·   {}   ·   {}/s   ·   {:.0}%", bytes(sent), bytes(rate as u64), fraction * 100.)));
        }
        let mut options = row().mt(px(10.)).gap(px(3.));
        if file.endpoint.can_send(&self.endpoint) {
            for (k, text, route) in [
                ("auto", self.tr("Авто", "Auto"), Route::Auto),
                ("direct", self.tr("Напрямую", "Direct"), Route::Direct),
                ("relay", self.tr("Через ПК", "Via PC"), Route::Relay),
            ] {
                options = options.child(self.button(k, "", text, cx, move |v, _, _| v.route = route)
                    .when(self.route == route, |b| b.bg(c["active"]).text_color(c["green"])));
            }
        } else {
            options = options.child(self.tr("Через ПК", "Via PC"));
        }
        let hint = match self.route {
            Route::Auto => self.tr("Если прямой SSH недоступен, файл пройдёт через ПК.",
                                   "If direct SSH is unavailable, the file will pass through this PC."),
            Route::Direct => self.tr("Только SSH между серверами. Нужен доступ по ключу.",
                                     "Only server-to-server SSH. Requires key access."),
            Route::Relay => self.tr("Потоковая передача без сохранения файла на ПК.",
                                    "Stream without saving a local copy."),
        };
        card = card.child(div().mt(px(6.)).text_size(px(12.)).text_color(c["text-2"]).child(hint));
        card.child(options.child(div().flex_1())
            .child(self.button("cancel", "", self.tr("Отмена", "Cancel"), cx, |v, _, _| v.pending = None))
            .child(self.button("send", "", self.tr("Копировать", "Copy"), cx, |v, _, _| v.start())
                .bg(c["green"]).text_color(rgb(0x10241d)).font_weight(FontWeight::SEMIBOLD)))
    }
}

impl Render for Browser {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.colors;
        let wide = f32::from(w.viewport_size().width) >= 535.;
        let bucket = matches!(self.endpoint, Endpoint::Bucket { .. });
        let green = c["green"];
        let identity = row().h_full().flex_1().min_w_0().pl(px(13.)).gap(px(9.))
            .child(row().size(px(28.)).flex_shrink_0().justify_center().rounded(px(8.))
                .bg(Hsla::from(green).opacity(0.12))
                .child(icon(if bucket { "globe" } else { "server" }).text_color(green)))
            .child(div().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD)
                .child(self.title.clone()))
            .child(div().flex_shrink_0().px(px(7.)).py(px(2.)).rounded(px(5.)).text_size(px(11.))
                .text_color(green).bg(Hsla::from(green).opacity(0.10))
                .child(if bucket { "S3" } else { "SFTP" }));
        #[cfg(windows)]
        let identity = Client::caption_area(identity);
        let rounded = cfg!(windows) && !w.is_maximized();
        let radius = window_frame::FILE_RADIUS as f32;
        let mut header = row().h(px(46.)).flex_shrink_0().bg(c["frame"])
            .when(rounded, |d| d.rounded_t(px(radius - 1.)))
            .border_b_1().border_color(c["border"]).child(identity);
        #[cfg(windows)]
        {
            let pin = if self.pinned {
                self.tr("Открепить окно", "Unpin window")
            } else {
                self.tr("Поверх всех окон", "Always on top")
            };
            header = header.child(self.button("pin", "pin", "", cx, |v, w, _| v.toggle_pin(w))
                .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(pin).build(w, cx))
                .when(self.pinned, |b| b.bg(c["active"])));
        }
        let dock = self.tr("Во вкладку", "Dock");
        header = header.child(self.button("dock", "enter", if wide { dock } else { "" }, cx,
            |v, w, cx| v.dock(w, cx))
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(dock).build(w, cx))
            .ml(px(5.)).mr(px(10.)).bg(c["elevated"]).border_1().border_color(c["border"]));
        #[cfg(windows)]
        {
            header = header
                .child(div().w(px(1.)).h(px(18.)).bg(c["control-border"]))
                .child(self.caption_buttons(w, cx));
        }
        let path = if self.path.is_empty() { "/".to_owned() } else { self.path.clone() };
        let nav = row().mt(px(6.)).h(px(40.)).flex_shrink_0().gap(px(4.)).px(px(13.))
            .child(self.button("parent", "arrowUp", "", cx, |v, _, _| v.up()))
            .child(row().h(px(32.)).min_w_0().flex_1().gap(px(9.)).px(px(11.))
                .rounded(px(7.)).bg(c["input"]).border_1().border_color(c["border"])
                .child(icon("folder").text_color(c["text-2"]))
                .child(div().flex_1().truncate().font_family("JetBrains Mono").text_size(px(12.)).child(path)))
            .child(self.button("reload", "refresh", "", cx, |v, _, _| {
                v.notice.clear(); v.list(v.path.clone())
            }));
        let mut head = row().mt(px(8.)).px(px(21.)).h(px(31.)).flex_shrink_0()
            .bg(c["elevated"]).text_size(px(12.)).text_color(c["text-2"])
            .border_y_1().border_color(c["border"])
            .child(div().flex_1().child(self.tr("Имя", "Name")))
            .child(div().w(px(96.)).child(self.tr("Размер", "Size")));
        if wide { head = head.child(div().w(px(126.)).child(self.tr("Изменён", "Modified"))); }
        let mut body = div().id("list").flex_1().min_h_0().px(px(9.)).py(px(5.)).overflow_y_scroll();
        for (i, entry) in self.items.iter().enumerate() {
            let hover = c["hover"];
            let active = self.selected == Some(i);
            let mut line = row().id(i).h(px(35.)).px(px(12.)).rounded(px(6.))
                .when(active, |r| r.bg(c["active"]))
                .when(!active, |r| r.hover(move |s| s.bg(hover)))
                .child(row().flex_1().min_w_0().gap(px(10.))
                    .child(icon(if entry.folder { "folder" } else { "file" })
                        .text_color(if entry.folder { rgb(0x599fea) } else { c["text-2"] }))
                    .child(div().flex_1().truncate().child(entry.name.clone())))
                .child(div().w(px(96.)).text_color(c["text-2"]).text_size(px(12.)).truncate()
                    .child(if entry.folder { "—".into() } else { bytes(entry.size) }));
            if wide {
                line = line.child(div().w(px(126.)).text_size(px(12.)).text_color(c["text-2"])
                    .child(files::timestamp(entry.modified, self.en)));
            }
            body = body.child(line.cursor_pointer().on_mouse_down(MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    if v.loading || v.pending.is_some() { return; }
                    v.selected = Some(i);
                    v.notice.clear();
                    v.failed = false;
                    if e.click_count == 2 && v.items[i].folder {
                        v.list(v.items[i].path.clone());
                    } else {
                        #[cfg(windows)]
                        v.begin_drag(i, cx);
                    }
                    cx.notify();
                })));
        }
        if self.items.is_empty() {
            body = body.child(div().p_4().text_color(c["text-2"]).child(if self.loading {
                self.tr("Загрузка…", "Loading…")
            } else { self.tr("Папка пуста", "Empty folder") }));
        }
        let mut root = div().size_full().flex().flex_col().bg(c["surface"]).text_color(c["text"])
            .when(rounded, |d| d.rounded(px(radius)).border_1().border_color(c["control-border"]))
            .when(self.hovering, |d| d.border_2().border_color(if self.endpoint.writable() { green } else { c["red"] }))
            .font_family("Segoe UI Variable").text_size(px(13.)).child(header).child(nav).child(head).child(body);
        if let Some(file) = &self.pending {
            root = root.child(self.transfer_panel(file, cx));
        } else {
            let hint = if self.hovering && self.endpoint.writable() {
                self.tr("Отпустите, чтобы выбрать способ передачи", "Release to choose the transfer route").into()
            } else if !self.notice.is_empty() { self.notice.clone() }
                else if self.loading { self.tr("Загрузка…", "Loading…").into() }
                else if !self.endpoint.writable() { self.tr("Только чтение", "Read only").into() }
                else { self.tr("Перетащите файл из другого окна", "Drop a file from another window").into() };
            root = root.child(row().h(px(51.)).flex_shrink_0().px(px(14.)).gap(px(6.))
                .border_t_1().border_color(c["border"])
                .child(div().min_w_0().flex_1().truncate().text_size(px(12.))
                    .text_color(if self.failed { c["red"] } else { c["text-2"] }).child(hint))
                .child(self.button("copy", "copy", self.tr("Копировать", "Copy"), cx, |v, _, _| v.copy()))
                .when(self.endpoint.writable(), |r| r.child(
                    self.button("paste", "paste", self.tr("Вставить", "Paste"), cx, |v, _, _| v.paste())
                        .bg(c["elevated"]).border_1().border_color(c["control-border"]))));
        }
        root
    }
}
