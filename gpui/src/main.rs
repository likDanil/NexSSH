//! Client implementation and matching Rust API for trusted Direct extensions.
pub mod direct;
use crate::i18n::ui;
use async_channel::Sender;
use gpui::*;
use gpui_component::{
    Root, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
};
use nexssh_core::{
    AuthKind, Core, Destination, EventSink, ForwardKind, ForwardSpec, Prompt, PromptReply, PtySize,
    Server, SessionEvent, SessionId, SessionStatus, ShellProfile, known_hosts::HostKeyStatus, sftp,
};
use std::{
    borrow::Cow,
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use terminal::Terminal;
#[derive(Clone, Default)]
struct FindStatus {
    count: i32,
    index: i32,
    invalid: bool,
}
#[cfg_attr(test, allow(dead_code))]
mod agents;
mod secure_tunnel;
mod remote;
use preferences as settings;
mod agent_host;
mod buckets;
mod connections;
mod detection;
mod dialogs;
#[cfg(windows)]
mod drag;
mod editor;
mod explorer;
mod extension_ui;
mod extension_host;
mod extension_slots;
mod files;
mod detached;
mod transfers;
mod fonts;
mod highlight;
#[path = "shared/translations.rs"]
mod i18n;
mod keyboard;
mod launch;
mod layout;
mod logger;
mod monitor;
mod overview;
mod navigation;
mod native_extensions;
mod server_extensions;
mod pane;
mod preferences;
mod reorder;
mod restore;
#[cfg(windows)]
mod startup;
mod terminal;
mod transcript;
mod updates;
mod window_frame;

struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        if path == "nex/extensions-banner.svg" {
            return Ok(Some(Cow::Borrowed(include_bytes!("extensions.svg"))));
        }
        if path == "nex/logo.png" {
            return Ok(Some(Cow::Borrowed(include_bytes!(
                "../../ui/src/assets/logo.png"
            ))));
        }
        if let Some(bytes) = include!(concat!(env!("OUT_DIR"), "/assets.rs")) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_component_assets::Assets.load(path)
    }
    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        gpui_component_assets::Assets.list(path)
    }
}

enum Message {
    Remote(Box<remote::Call>),
    #[cfg(windows)]
    Launch(launch::Request),
    #[cfg(windows)]
    Upload(SessionId, usize, String, Vec<std::path::PathBuf>),
    Agents(agents::Event),
    Metrics(usize, SessionId, Box<nexssh_core::metrics::Metrics>),
    Probe(usize, SessionId, monitor::Probe),
    Reachability(overview::Check),
    Event(usize, SessionEvent),
    Frame(usize),
    CheckUi,
    Notice(String),
    Files(SessionId, usize, anyhow::Result<(String, Vec<sftp::Entry>)>),
    Fonts(Vec<String>),
    Editors(Vec<(String, String)>),
    EditsChanged,
    EditReady(files::EditRequest, nexssh_core::edit::EditId),
    EditPrompt(files::EditRequest),
    Shells(Vec<ShellProfile>),
}
struct Sink {
    seen: std::sync::atomic::AtomicBool,
    separator: Option<&'static str>,
    token: usize,
    term: Arc<Mutex<Terminal>>,
    tx: Sender<Message>,
}
impl EventSink for Sink {
    fn event(&self, event: SessionEvent) {
        // Serialize the marker with terminal bytes so it always precedes the new prompt.
        if let Some(msg) = self.separator
            && matches!(
                event,
                SessionEvent::Status {
                    status: SessionStatus::Connected,
                    ..
                }
            )
            && self.seen.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            let stamp = chrono::Local::now().format("%H:%M:%S");
            self.output(format!("\r\n──── {msg} · {stamp} ────\r\n").into_bytes());
        }
        let _ = self.tx.try_send(Message::Event(self.token, event));
    }
    fn output(&self, bytes: Vec<u8>) {
        let mut t = self.term.lock().unwrap();
        let notify = !t.pending_output;
        t.pending_output = true;
        t.process(&bytes);
        drop(t);
        if notify {
            let _ = self.tx.try_send(Message::Frame(self.token));
        }
    }
}
/// Identity is independent of the display title, language and profile ordering.
/// Never serialize the running command (it can include arguments and environment variables).
#[derive(Clone)]
struct LocalShell {
    profile: String,
    command: nexssh_core::LocalCommand,
}
struct Tab {
    interactive_agent: bool,
    slot: u64,
    pinned: bool,
    link: connections::Link,
    panel: transcript::Panel,
    bucket: Option<Box<dialogs::s3::State>>,
    local_shell: Option<LocalShell>,
    pending_target: Option<serde_json::Value>,
    id: SessionId,
    token: usize,
    title: String,
    remote: bool,
    server: Option<Server>,
    status: SessionStatus,
    term: Arc<Mutex<Terminal>>,
    log: VecDeque<String>,
    forwards: Vec<nexssh_core::forward::ForwardInfo>,
}
struct Files {
    scroll: ScrollHandle,
    menu_y: f32,
    selected: Option<String>,
    path: String,
    entries: Vec<sftp::Entry>,
    last_error: Option<String>,
    busy: bool,
}
pub struct Client {
    remote_panel: remote::Panel,
    remote_networks: Entity<InputState>,
    links: connections::Controls,
    buckets: Vec<buckets::Profile>,
    s3: dialogs::s3::State,
    hub: dialogs::activity::Hub,
    integration: agent_host::Integration,
    core: Arc<Core>,
    runtime: tokio::runtime::Runtime,
    tx: Sender<Message>,
    seq: usize,
    tabs: Vec<Tab>,
    active: Option<SessionId>,
    servers: nexssh_core::StoreData,
    shells: Vec<ShellProfile>,
    // Queue folder requests only until shell detection completes.
    launch_dirs: Option<Vec<PathBuf>>,
    focus: FocusHandle,
    files_focus: FocusHandle,
    filter: Entity<InputState>,
    modal: Option<dialogs::Modal>,
    keyboard: Option<keyboard::Mode>,
    held_secret: Option<Entity<InputState>>,
    pending: VecDeque<(SessionId, u64, Prompt)>,
    notice: String,
    theme: usize,
    extensions: nexssh_extensions::Registry,
    extension_result: Option<Result<String, String>>,
    extension_busy: bool,
    extension_panel: Option<extension_ui::Panel>,
    extension_bus: extension_slots::Bus,
    extension_list: dialogs::panels::ExtensionList,
    direct_modules: std::collections::BTreeMap<String, direct::Hooks>,
    direct_cache: std::collections::BTreeMap<String, direct::Loaded>,
    font: f32,
    pub sidebar: bool,
    pub compact: bool,
    compact_search: bool,
    english: bool,
    double: bool,
    system_theme: bool,
    system_language: bool,
    terminal_font: String,
    options: preferences::Settings,
    fonts: Vec<String>,
    editors: Vec<(String, String)>,
    edits: Arc<nexssh_core::edit::Edits>,
    edit_prompts: VecDeque<files::EditRequest>,
    copy_select: bool,
    quick_folded: std::collections::HashSet<String>,
    shell_click: u64,
    collapsed: std::collections::HashSet<(bool, String)>,
    picked: Option<String>,
    nav: navigation::Sidebar,
    sidebar_width: f32,
    add_hover: bool,
    updater: updates::Updater,
    tray_available: bool,
    #[cfg(windows)]
    start_with_windows: Option<bool>,
    commands_collapsed: bool,
    commands_fraction: f32,
    resize_commands: Option<(f32, f32)>,
    maximized: bool,
    viewport_width: f32,
    viewport_height: f32,
    resize_from: Option<(f32, f32)>,

    highlight: bool,
    files: Option<Files>,
    file_request: usize,
    #[cfg(windows)]
    drag: drag::State,
    location: Entity<InputState>,
    files_width: f32,
    resize_files: Option<(f32, f32)>,
    file_sort: (usize, bool),
    auto_files: bool,
    tabs_scroll: ScrollHandle,
    tab_drag: Option<WeakEntity<layout::TabDragPreview>>,
    grid: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    selection_drag: Option<Task<()>>,
    smoke: bool,
    checking: bool,
    cursor_visible: bool,
    monitors: Vec<tokio::task::JoinHandle<()>>,
    overview: overview::Overview,
    epoch: usize,
    metrics: monitor::History,
    metric_hover: Option<usize>,
    pub show_status: bool,
    auto_hide: bool,
    scrollback: usize,
    line_height: f32,
}
impl Drop for Client {
    fn drop(&mut self) {
        for task in self.monitors.drain(..) {
            task.abort();
        }
        self.remote_panel.stop();
        self.integration.shutdown();
        self.edits.stop_all();
        self.core.sessions.close_all();
    }
}
impl Client {
    fn new(
        core: Arc<Core>,
        smoke: bool,
        runtime: tokio::runtime::Runtime,
        launch: launch::Request,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = async_channel::unbounded();
        let notify = tx.clone();
        let edits = nexssh_core::edit::Edits::new(
            core.sessions.clone(),
            std::env::temp_dir().join("NexSSH-gpui-edit"),
            Box::new(move |_| {
                let _ = notify.try_send(Message::EditsChanged);
            }),
        );
        let sender = tx.clone();
        runtime.spawn_blocking(move || {
            let _ = sender.try_send(Message::Shells(nexssh_core::local::shells()));
            let _ = sender.try_send(Message::Editors(
                editor::editors()
                    .into_iter()
                    .map(|e| (e.id, e.name))
                    .collect(),
            ));
            let _ = sender.try_send(Message::Fonts(fonts::discover()));
        });
        cx.spawn_in(w, async move |view, cx| {
            while let Ok(m) = rx.recv().await {
                if view
                    .update_in(cx, |v, w, cx| {
                        v.receive(m, w, cx);
                        for m in std::iter::from_fn(|| rx.try_recv().ok()).take(128) {
                            v.receive(m, w, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        w.focus(&focus);
        let filter = cx.new(|cx| InputState::new(w, cx).placeholder(ui("sidebar.search")));
        cx.subscribe_in(&filter, w, |v, _, e: &InputEvent, w, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) && v.modal.is_none() {
                let q = v.filter.read(cx).value().to_lowercase();
                if let Some(p) = v.buckets.iter().find(|p| p.matches(&q)).cloned() {
                    v.open_bucket(p, false, w, cx);
                } else if let Some(s) = v.matching(cx).first() {
                    v.connect(Some((*s).clone()), None, w, cx);
                }
            }
            cx.notify()
        })
        .detach();
        let read = |name: &str| -> serde_json::Value {
            std::fs::read(core.data_dir.join(name))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default()
        };
        let prefs = read("gpui-settings.json");
        let mut options = preferences::Settings::from_profiles(
            read("settings.json"),
            read("native-settings.json"),
            &prefs,
        );
        if prefs["confirmPaste"] == false && prefs["options"].is_null() {
            options.value["pasteWarning"] = "never".into()
        }
        let old = &options.value;
        let theme = prefs["theme"]
            .as_u64()
            .map(|n| (n as usize).min(3))
            .or_else(|| {
                layout::THEMES
                    .iter()
                    .position(|k| Some(*k) == old["theme"].as_str())
            })
            .unwrap_or(2);
        let font = prefs["font"]
            .as_f64()
            .or_else(|| old["fontSize"].as_f64())
            .unwrap_or(13.)
            .clamp(9., 32.) as f32;
        Theme::change(
            if theme == 0 {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            },
            Some(w),
            cx,
        );
        let servers = core.store.snapshot();
        let location = cx.new(|cx| InputState::new(w, cx));
        cx.subscribe_in(&location, w, |v, input, e: &InputEvent, w, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) && v.files.is_some() && v.modal.is_none()
            {
                let path = input.read(cx).value().to_string();
                v.list_files(path, None);
                w.focus(&v.focus);
                cx.notify()
            }
        })
        .detach();
        let installed = window_frame::install(w);
        direct::clean_cache(&core.data_dir);
        #[cfg(windows)]
        let zones = drag::incoming::register(w, tx.clone());
        let mut v = Self {
            buckets: buckets::load(&core).unwrap_or_default(),
            s3: Default::default(),
            hub: dialogs::activity::Hub::load(&options),
            remote_panel: remote::Panel::load(&core.data_dir),
            extensions: nexssh_extensions::Registry::load(&core.data_dir),
            extension_result: None,
            extension_busy: false,
            extension_panel: None,
            extension_bus: Default::default(),
            extension_list: Default::default(),
            direct_modules: Default::default(),
            direct_cache: Default::default(),
            remote_networks: cx.new(|cx| InputState::new(w, cx)
                .placeholder("10.7.0.2, 172.16.4.0/24")
                .default_value(options.text("remoteVpnNetworks").to_owned())),
            integration: agent_host::Integration::new(&core, &runtime, &tx, &options.value),
            servers,
            core,
            runtime,
            tx,
            seq: 0,
            tabs: vec![],
            active: None,
            shells: vec![],
            launch_dirs: Some(vec![]),
            focus,
            files_focus: cx.focus_handle(),
            filter,
            modal: None,
            keyboard: None,
            held_secret: None,
            pending: VecDeque::new(),
            notice: String::new(),
            theme,
            font,
            sidebar: prefs["sidebar"].as_bool().unwrap_or(true),
            compact: prefs["compact"]
                .as_bool()
                .or_else(|| old["compactNavigation"].as_bool())
                .unwrap_or(false),
            english: prefs["english"]
                .as_bool()
                .unwrap_or(old["language"] == "en"),
            system_theme: prefs["systemTheme"]
                .as_bool()
                .unwrap_or(old["theme"] == "system"),
            system_language: prefs["systemLanguage"]
                .as_bool()
                .unwrap_or(old["language"] == "system"),
            terminal_font: prefs["fontFamily"]
                .as_str()
                .or_else(|| old["fontFamily"].as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("JetBrains Mono")
                .to_string(),
            fonts: Vec::new(),
            editors: Vec::new(),
            edits,
            edit_prompts: VecDeque::new(),
            copy_select: prefs["copySelect"]
                .as_bool()
                .unwrap_or(options.boolean("copyOnSelect")),
            double: prefs["double"]
                .as_bool()
                .unwrap_or(old["connectionClick"] != "single"),
            compact_search: false,
            quick_folded: Default::default(),
            shell_click: 0,
            collapsed: Default::default(),
            picked: None,
            nav: Default::default(),
            updater: updates::Updater::default(),
            tray_available: installed,
            #[cfg(windows)]
            start_with_windows: None,
            commands_collapsed: false,
            commands_fraction: 1. / 3.,
            resize_commands: None,
            maximized: w.is_maximized(),
            viewport_width: w.viewport_size().width.into(),
            viewport_height: w.viewport_size().height.into(),
            add_hover: false,
            sidebar_width: prefs["sidebarWidth"]
                .as_f64()
                .or_else(|| old["sidebarWidth"].as_f64())
                .unwrap_or(240.)
                .clamp(190., 380.) as f32,
            resize_from: None,
            highlight: prefs["highlight"]
                .as_bool()
                .or_else(|| old["highlightKeywords"].as_bool())
                .unwrap_or(false),
            scrollback: old["scrollback"]
                .as_u64()
                .unwrap_or(10000)
                .clamp(1000, 100000) as usize,
            line_height: prefs["lineHeight"]
                .as_f64()
                .or_else(|| old["lineHeight"].as_f64())
                .unwrap_or(1.25)
                .clamp(1., 2.) as f32,
            monitors: Vec::new(),
            overview: Default::default(),
            epoch: 0,
            links: Default::default(),
            metrics: Default::default(),
            metric_hover: None,
            show_status: prefs["status"]
                .as_bool()
                .or_else(|| old["statusBar"].as_bool())
                .unwrap_or(true),
            auto_hide: prefs["autoHide"]
                .as_bool()
                .or_else(|| old["sidebarAutoHide"].as_bool())
                .unwrap_or(false),
            files: None,
            file_request: 0,
            #[cfg(windows)]
            drag: drag::State {
                zones,
                installed,
                ..Default::default()
            },
            location,
            files_width: prefs["filesWidth"]
                .as_f64()
                .or_else(|| old["filesWidth"].as_f64())
                .unwrap_or(380.)
                .clamp(300., 640.) as f32,
            resize_files: None,
            file_sort: (
                match options.text("filesSort") {
                    "size" => 1,
                    "modified" => 2,
                    _ => 0,
                },
                options.boolean("filesSortDesc"),
            ),
            auto_files: prefs["filesOpen"]
                .as_bool()
                .or_else(|| old["filesOpen"].as_bool())
                .unwrap_or(false),
            options,
            tabs_scroll: ScrollHandle::new(),
            tab_drag: None,
            grid: Default::default(),
            selection_drag: None,
            smoke,
            checking: false,
            cursor_visible: true,
        };
        if v.system_language {
            v.english = dialogs::panels::system_english()
        }
        if v.system_theme {
            v.theme = dialogs::panels::system_theme(w);
            Theme::change(
                if v.theme == 0 {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                },
                Some(w),
                cx,
            );
        }
        v.set_language(w, cx);
        v.sync_keyboard(w, cx);
        cx.observe_window_activation(w, |v, w, cx| {
            if w.is_window_active() {
                v.sync_keyboard(w, cx);
            } else {
                v.hide_secret(w, cx);
            }
        })
        .detach();
        cx.spawn_in(w, async move |view, cx| {
            loop {
                Timer::after(Duration::from_millis(115)).await;
                if view
                    .update_in(cx, |v, w, cx| {
                        // Win+Space can change the input language without a GPUI keystroke.
                        if !w.is_window_active() {
                            return;
                        }
                        v.sync_keyboard(w, cx);
                        if v.tabs.iter().any(|t| {
                            t.status == SessionStatus::Connecting
                                || t.link.lost && !t.link.exhausted
                        }) {
                            cx.notify()
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let mut news = if smoke {
            None
        } else {
            updates::whats_new(&v.core.data_dir, v.english)
        };
        cx.spawn_in(w, async move |view, cx| {
            loop {
                Timer::after(Duration::from_millis(530)).await;
                if view
                    .update_in(cx, |v, w, cx| {
                        v.tick_links(w, cx);
                        v.overview_tick(w, cx);
                        v.activity_tick(w, cx);
                        v.tick_extensions(w,cx);
                        if v.modal.is_none()
                            && w.is_window_active()
                            && let Some(notes) = news.take()
                        {
                            v.dialog(dialogs::Kind::WhatsNew(notes), w, cx);
                            updates::mark_seen(&v.core.data_dir);
                        }
                        #[cfg(windows)]
                        v.poll_drag(cx);
                        if v.updater.poll() {
                            cx.notify();
                        }
                        if let Some(state) = v.integration.tunnel.status() {
                            v.update_tunnel(state, w, cx);
                        }
                        if v.options.boolean("cursorBlink")
                            && v.modal.is_none()
                            && v.active.is_some()
                            && w.is_window_active()
                        {
                            v.cursor_visible = !v.cursor_visible;
                            cx.notify()
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        if !smoke {
            if v.options.boolean("remoteAutoStart") {
                v.start_remote();
            }
            if v.options.boolean("autoUpdateCheck") {
                v.updater.check();
            }
            let client = cx.weak_entity();
            w.on_window_should_close(cx, move |w, cx| {
                client
                    .update(cx, |v, cx| v.request_close(w, cx))
                    .unwrap_or(true)
            });
            v.apply_launch(launch, w, cx);
            if v.tabs.is_empty() && v.launch_dirs.as_ref().is_none_or(Vec::is_empty) {
                v.offer_tabs(w, cx)
            }
        }
        if smoke {
            let cmd = nexssh_core::LocalCommand {
                program: if cfg!(windows) { "cmd.exe" } else { "/bin/sh" }.into(),
                args: if cfg!(windows) {
                    vec!["/d".into(), "/q".into()]
                } else {
                    vec![]
                },
                env: vec![],
                cwd: Some(v.core.data_dir.clone()),
            };
            v.start(
                None,
                Some((
                    "Smoke".into(),
                    LocalShell {
                        profile: "custom".into(),
                        command: cmd,
                    },
                )),
                w,
                cx,
            );
            cx.spawn_in(w, async move |this, cx| {
                Timer::after(Duration::from_secs(15)).await;
                let _ = this.update_in(cx, |v, _, _| {
                    if v.smoke {
                        eprintln!("GPUI smoke timed out");
                        std::process::exit(2)
                    }
                });
            })
            .detach();
        }
        v.publish_profiles();
        native_extensions::start(&mut v,w,cx);
        if !smoke && !std::env::args().skip(1).any(|arg|arg=="--no-native") {
            v.restore_native(w,cx);
        }
        v
    }
    fn sync_options(&mut self) {
        let o = &mut self.options.value;
        o["language"] = if self.system_language {
            "system"
        } else if self.english {
            "en"
        } else {
            "ru"
        }
        .into();
        o["theme"] = if self.system_theme {
            "system"
        } else {
            layout::THEMES[self.theme]
        }
        .into();
        o["fontFamily"] = if self.terminal_font == fonts::BUNDLED {
            ""
        } else {
            &self.terminal_font
        }
        .into();
        o["fontSize"] = self.font.into();
        o["lineHeight"] = self.line_height.into();
        o["sidebarWidth"] = self.sidebar_width.into();
        o["filesWidth"] = self.files_width.into();
        o["filesOpen"] = self.auto_files.into();
        o.as_object_mut().unwrap().remove("gpuAcceleration");
        o["connectionClick"] = if self.double { "double" } else { "single" }.into();
        o["compactNavigation"] = self.compact.into();
        o["sidebarAutoHide"] = self.auto_hide.into();
        o["statusBar"] = self.show_status.into();
        o["copyOnSelect"] = self.copy_select.into();
        o["highlightKeywords"] = self.highlight.into();
        o["filesSort"] = ["name", "size", "modified"][self.file_sort.0].into();
        o["filesSortDesc"] = self.file_sort.1.into();
    }
    fn patch(&mut self, key: &str, value: &str) {
        #[cfg(windows)]
        if key == "startWithWindows" {
            if self.start_with_windows.is_none() {
                return;
            }
            let enabled = value == "true";
            let result = startup::set(enabled);
            if result.is_ok() {
                self.start_with_windows = Some(enabled);
            }
            if let Some(m) = self.modal.as_mut() {
                m.error = result.err().map(|e| e.to_string()).unwrap_or_default();
            }
            return;
        }
        let result = self.options.set(key, value);
        if let Some(m) = self.modal.as_mut() {
            m.pick = None;
            m.error = result.as_ref().err().cloned().unwrap_or_default();
        }
        if result.is_err() {
            return;
        }
        if key == "explorerMenu"
            && let Err(e) = explorer::apply(self.options.boolean(key))
        {
            self.notice = e.to_string();
        }
        if key == "autoUpdateCheck" && self.options.boolean(key) && !self.updater.offer() {
            self.updater.check();
        }
        self.apply_options();
        self.update_agent_config();
        self.save()
    }
    fn apply_options(&mut self) {
        let o = &self.options;
        self.terminal_font = fonts::resolve(Some(&self.fonts), o.text("fontFamily")).to_owned();
        self.font = o.number("fontSize") as f32;
        self.line_height = o.number("lineHeight") as f32;
        self.scrollback = o.number("scrollback") as usize;
        self.double = o.text("connectionClick") == "double";
        self.compact = o.boolean("compactNavigation");
        self.auto_hide = o.boolean("sidebarAutoHide");
        self.copy_select = o.boolean("copyOnSelect");
        self.highlight = o.boolean("highlightKeywords");
        self.file_sort = (
            match o.text("filesSort") {
                "size" => 1,
                "modified" => 2,
                _ => 0,
            },
            o.boolean("filesSortDesc"),
        );
        if self.show_status != o.boolean("statusBar") {
            self.show_status = o.boolean("statusBar");
            self.monitor_active()
        }
    }
    fn restore_options(
        &mut self,
        settings: serde_json::Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.options = preferences::Settings::from_profiles(
            settings,
            serde_json::Value::Null,
            &serde_json::Value::Null,
        );
        self.remote_panel.stop();
        self.remote_networks.update(cx, |input, cx| input.set_value("", w, cx));
        self.hub = dialogs::activity::Hub::load(&self.options);
        self.system_language = self.options.text("language") == "system";
        self.english = i18n::resolve(self.options.text("language")) == "en";
        self.system_theme = self.options.text("theme") == "system";
        self.theme = layout::THEMES
            .iter()
            .position(|k| *k == self.options.text("theme"))
            .unwrap_or_else(|| dialogs::panels::system_theme(w));
        self.sidebar_width = self.options.number("sidebarWidth") as f32;
        self.files_width = self.options.number("filesWidth") as f32;
        self.auto_files = self.options.boolean("filesOpen");
        Theme::change(
            if self.theme == 0 {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            },
            Some(w),
            cx,
        );
        self.set_language(w, cx);
        self.apply_options();
        self.update_agent_config();
        self.save()
    }
    fn save(&mut self) {
        self.sync_options();
        let result = (|| -> anyhow::Result<()> {
            let mut file = tempfile::NamedTempFile::new_in(&self.core.data_dir)?;
            serde_json::to_writer(
                &mut file,
                &serde_json::json!({
                    "theme": self.theme,
                    "font": self.font,
                    "sidebar": self.sidebar,
                    "highlight": self.highlight,
                    "compact": self.compact,
                    "english": self.english,
                    "double": self.double,
                    "sidebarWidth": self.sidebar_width,
                    "status": self.show_status,
                    "autoHide": self.auto_hide,
                    "lineHeight": self.line_height,
                    "systemTheme": self.system_theme,
                    "systemLanguage": self.system_language,
                    "fontFamily": self.terminal_font,
                    "options":self.options.value,
                    "copySelect": self.copy_select,
                    "filesOpen": self.auto_files,
                    "filesWidth": self.files_width
                }),
            )?;
            file.persist(self.core.data_dir.join("gpui-settings.json"))?;
            Ok(())
        })();
        if let Err(e) = result {
            self.notice = e.to_string()
        }
    }
    fn matching(&self, cx: &App) -> Vec<&Server> {
        let q = self.filter.read(cx).value().to_lowercase();
        self.servers
            .servers
            .iter()
            .filter(|s| {
                q.is_empty()
                    || format!("{} {} {}", s.name, s.destination(), s.group)
                        .to_lowercase()
                        .contains(&q)
            })
            .collect()
    }
    fn current(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| Some(t.id) == self.active)
    }
    fn select(&mut self, id: Option<SessionId>, w: &mut Window, cx: &mut Context<Self>) {
        if self.active != id {
            self.selection_drag = None;
            if let Some(old) = self.tabs.iter_mut().find(|t| Some(t.id) == self.active) {
                old.panel.hidden = self.integration.hidden;
                old.panel.collapsed = self.commands_collapsed;
                old.panel.fraction = self.commands_fraction;
                old.panel.dragging = false;
            }
            let p = self
                .tabs
                .iter()
                .find(|t| Some(t.id) == id)
                .map(|t| &t.panel);
            self.integration.hidden = p.is_some_and(|p| p.hidden);
            self.commands_collapsed = p.is_some_and(|p| p.collapsed);
            self.commands_fraction = p.map_or(1. / 3., |p| p.fraction);
        }
        self.active = id;
        self.sync_tab_view();
        if self.auto_hide {
            self.sidebar = id.is_none()
        }
        self.picked = None;
        self.follow_active_server();
        if let Some(i) = self.tabs.iter().position(|t| Some(t.id) == id) {
            self.tabs_scroll.scroll_to_item(i);
            let handle = self.tabs_scroll.clone();
            w.on_next_frame(move |w, _| {
                handle.scroll_to_item(i);
                w.refresh()
            });
        }
        self.monitor_active();
        self.files = None;
        if self.auto_files
            && self
                .current()
                .is_some_and(|t| t.remote && t.status == SessionStatus::Connected)
        {
            self.show_files();
        }
        self.notice.clear();
        if self
            .current()
            .and_then(|t| t.bucket.as_ref())
            .is_some_and(|b| b.dirty)
        {
            self.refresh_bucket(w, cx)
        }
        w.focus(&self.focus);
        cx.notify();
    }
    fn close(&mut self, id: SessionId, w: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.iter().any(|t| t.id == id && t.pinned) {
            self.notice = self
                .tr("Сначала открепите вкладку", "Unpin this tab before closing")
                .into();
            cx.notify();
            return;
        }
        if self.guard_activity(Some(id), w, cx) {
            return;
        }
        self.finish_close(id, w, cx)
    }
    fn finish_close(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        self.hub.dirty = true;
        self.pending.retain(|p| p.0 != id);
        if self
            .tabs
            .iter()
            .any(|t| t.id == id && t.pending_target.is_none() && t.bucket.is_none())
        {
            self.agent_tab_closed(id);
            self.edit_prompts.retain(|r| r.session != id);
            self.edits.stop_session(id);
            self.core.sessions.close(id);
        }
        if let Some(tab) = self.tabs.iter().find(|t| t.id == id) {
            self.nav.forget(tab.slot);
        }
        self.tabs.retain(|t| t.id != id);
        self.sync_tab_view();
        self.metrics.retain(|other| other != id);
        if self.active == Some(id) {
            self.select(self.tabs.last().map(|t| t.id), w, cx)
        } else if self.active.is_none() {
            self.monitor_active();
        }
        cx.notify()
    }
    fn connect(
        &mut self,
        server: Option<Server>,
        shell: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connect_in(server, shell, None, w, cx)
    }
    fn connect_in(
        &mut self,
        server: Option<Server>,
        shell: Option<usize>,
        cwd: Option<&std::path::Path>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let local = if server.is_none() {
            let selected = self.options.text("localShell");
            if (shell.is_none() && selected == "custom") || shell == Some(self.shells.len()) {
                match nexssh_core::LocalCommand::parse(self.options.text("localShellCommand"), cwd)
                {
                    Ok(cmd) => self.start(
                        None,
                        Some((
                            self.tr("Терминал", "Terminal").to_string(),
                            LocalShell {
                                profile: "custom".into(),
                                command: cmd,
                            },
                        )),
                        w,
                        cx,
                    ),
                    Err(e) => {
                        self.notice = e.to_string();
                        cx.notify()
                    }
                }
                return;
            }
            let Some(s) = shell
                .and_then(|i| self.shells.get(i))
                .or_else(|| self.shells.iter().find(|s| s.id == selected))
                .or_else(|| self.shells.iter().find(|s| s.default))
                .or(self.shells.first())
            else {
                self.notice = ui("gpui.noShells").into();
                cx.notify();
                return;
            };
            Some((
                s.name.clone(),
                LocalShell {
                    profile: s.id.clone(),
                    command: s.command(cwd),
                },
            ))
        } else {
            None
        };
        self.start(server, local, w, cx);
    }
    fn start(
        &mut self,
        server: Option<Server>,
        local: Option<(String, LocalShell)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.seq += 1;
        let token = self.seq;
        let mut t = Terminal::with_scrollback(30, 100, self.scrollback);
        t.dirty = false;
        let term = Arc::new(Mutex::new(t));
        let sink = Arc::new(Sink {
            seen: Default::default(),
            separator: server
                .as_ref()
                .map(|_| self.tr("Новый сеанс SSH", "New SSH session")),
            token,
            term: term.clone(),
            tx: self.tx.clone(),
        });
        let size = PtySize::new(100, 30);
        let guard = self.runtime.enter();
        let local_shell = local.as_ref().map(|(_, cmd)| cmd.clone());
        let saved = server.clone();
        let (id, title, remote) = if let Some(s) = server {
            let title = if s.name.is_empty() {
                s.destination()
            } else {
                s.name.clone()
            };
            (self.core.sessions.open(s, size, sink), title, true)
        } else if let Some((name, cmd)) = local {
            (
                self.core.sessions.open_local(cmd.command, size, sink),
                name,
                false,
            )
        } else {
            return;
        };
        drop(guard);
        if let Some(s) = &saved {
            self.integration.controller.register_ssh_tab(id, &s.id);
        } else {
            let scope = self.integration.controller.local.scope();
            if scope.mode == nexssh_core::AgentAccess::Allow && scope.tab.is_none() {
                let _ = self.integration.controller.local.claim(scope.revision, id);
            }
        }
        self.tabs.push(Tab {
            interactive_agent: false,
            slot: getrandom::u64().expect("tab identifier"),
            pinned: false,
            panel: Default::default(),
            link: Default::default(),
            bucket: None,
            local_shell,
            pending_target: None,
            token,
            id,
            title,
            remote,
            server: saved,
            term,
            status: SessionStatus::Connecting,
            log: VecDeque::new(),
            forwards: vec![],
        });
        self.sync_tab_view();
        if !self.hub.background {
            self.select(Some(id), w, cx);
        }
    }
    fn show_files(&mut self) {
        let path = self
            .current()
            .and_then(|t| t.server.as_ref())
            .and_then(|s| s.sftp_root.clone())
            .unwrap_or_else(|| ".".into());
        self.list_files(path, None);
    }
    fn monitor_active(&mut self) {
        self.epoch += 1;
        self.metric_hover = None;
        self.metrics
            .retain(|id| self.tabs.iter().any(|t| t.id == id));
        for task in self.monitors.drain(..) {
            task.abort();
        }
        let home = self.active.is_none();
        if (!home || !self.overview_running())
            && let Some(batch) = self.overview.batch.take()
        {
            batch.abort();
        }
        if (home && !self.overview_running()) || (!home && !self.show_status) {
            return;
        }
        // One worker per saved server on the overview. A terminal still monitors
        // only its own session, including ad hoc connections.
        let slots = if home {
            self.servers.servers.iter().filter_map(|s| self.live_slot(s)).collect()
        } else {
            self.tabs.iter().position(|t| Some(t.id) == self.active
                && t.remote && t.status == SessionStatus::Connected).into_iter().collect::<Vec<_>>()
        };
        let permits = Arc::new(tokio::sync::Semaphore::new(4));
        for index in slots {
            let task = self.watch_metrics(&self.tabs[index], permits.clone(), home);
            self.monitors.push(task);
        }
    }

    fn watch_metrics(
        &self,
        tab: &Tab,
        permits: Arc<tokio::sync::Semaphore>,
        home: bool,
    ) -> tokio::task::JoinHandle<()> {
        let id = tab.id;
        let mode = tab
            .server
            .as_ref()
            .map(|s| s.resource_monitoring)
            .unwrap_or_default();
        let profile_pty = tab.server.as_ref().is_some_and(|s| s.agent_interactive_ssh);
        let agent_pty = tab.interactive_agent;
        let term = tab.term.clone();
        let epoch = self.epoch;
        let tx = self.tx.clone();
        let core = self.core.clone();
        self.runtime.spawn(async move {
            use nexssh_core::model::ResourceMonitoring;
            // Do not probe a network CLI to identify it. Wait for the main shell's
            // greeting, unless the profile or the requested command already decides.
            let screen = if mode == ResourceMonitoring::Auto && !profile_pty && !agent_pty {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                term.lock().unwrap().history(128)
            } else {
                String::new()
            };
            let probe = monitor::Probe::decide(mode, profile_pty, agent_pty, &screen);
            if tx.send(Message::Probe(epoch, id, probe)).await.is_err()
                || probe != monitor::Probe::Linux
            {
                return;
            }
            let mut first = true;
            loop {
                let result = {
                    let Ok(_permit) = permits.acquire().await else { return };
                    nexssh_core::metrics::read(&core.sessions, id).await
                };
                let delay = match result {
                    Ok(m) => {
                        if mode == ResourceMonitoring::Auto && m.is_empty() {
                            // Avoid repeatedly sending unsupported commands.
                            return;
                        }
                        let delay = monitor::interval(&m, first);
                        first = m.cpu.is_none();
                        if tx.send(Message::Metrics(epoch, id, Box::new(m))).await.is_err() {
                            break;
                        }
                        delay
                    }
                    Err(_) => monitor::retry(),
                };
                let delay = if home && !first {
                    delay.max(Duration::from_secs(4))
                } else {
                    delay
                };
                tokio::time::sleep(delay).await;
            }
        })
    }
    fn receive(&mut self, m: Message, w: &mut Window, cx: &mut Context<Self>) {
        match m {
            #[cfg(windows)]
            Message::Launch(request) => {
                window_frame::activate(w, self.tray_available);
                self.apply_launch(request, w, cx);
            }
            Message::Remote(call) => {
                self.remote_call(*call, w, cx);
                return;
            }
            Message::Agents(event) => self.agent_event(event, w, cx),
            Message::CheckUi => {
                if !self.smoke || self.checking {
                    return;
                }
                self.checking = true;
                if std::env::args().any(|arg| arg == "--smoke-commands") {
                    self.preview_commands(w, cx);
                    return;
                }
                cx.spawn_in(w, async move |view, cx| {
                    use dialogs::Kind;
                    #[cfg(debug_assertions)]
                    if let Ok(hash) = std::env::var("NEXSSH_TEST_STABLE_SHA256") {
                        view.update_in(cx, |v,w,cx|v.smoke_restore_stable(&hash,w,cx)).unwrap();
                        for _ in 0..100 {
                            Timer::after(Duration::from_millis(30)).await;
                            if view.update_in(cx, |v,_,_| !v.extension_busy).unwrap(){break}
                        }
                        view.update_in(cx, |v,w,cx|{
                            let id="nexssh.stable-focus";
                            assert!(v.extension_bus.has_mounts(id),"{:?} {:?}",v.extensions.warnings,v.extension_result);
                            v.toggle_direct(id,w,cx);
                            assert!(!v.extension_bus.has_mounts(id));
                            assert!(!nexssh_extensions::Registry::load(&v.core.data_dir).approved(id));
                            println!("STABLE_AUTOSTART_OK");
                        }).unwrap();
                    }
                    #[cfg(debug_assertions)]
                    if let Ok(hash) = std::env::var("NEXSSH_TEST_DIRECT_SHA256") {
                        for _ in 0..2 {
                            view.update_in(cx, |v,w,cx|v.smoke_direct(&hash,w,cx)).unwrap();
                            Timer::after(Duration::from_millis(250)).await;
                            view.update_in(cx, |v,w,cx| {
                                let before=v.compact;
                                v.toggle_direct("nexssh.direct-demo",w,cx);
                                assert_ne!(before,v.compact);
                                println!("GPUI_DIRECT_DEACTIVATED");
                            }).unwrap();
                        }
                    }
                    #[cfg(debug_assertions)]
                    if std::env::var_os("NEXSSH_SMOKE_EXTENSIONS").is_some() {
                        for step in 0..4 {
                            view.update_in(cx, |v, w, cx| v.exercise_panel(step, w, cx)).unwrap();
                            Timer::after(Duration::from_millis(130)).await;
                            for _ in 0..100 {
                                if view.update_in(cx, |v, _, _| !v.extension_busy).unwrap() {
                                    break;
                                }
                                Timer::after(Duration::from_millis(30)).await;
                            }
                        }
                        view.update_in(cx, |v, _, _| v.verify_panel()).unwrap();
                    }
                    for kind in [
                        Kind::Settings,
                        Kind::Shell,
                        Kind::Edit(Box::new(Server {
                            host: "127.0.0.1".into(),
                            name: "Smoke".into(),
                            ..Server::default()
                        })),
                        Kind::Search,
                        Kind::Quick,
                        Kind::Forward,
                        Kind::Auth(
                            0,
                            Prompt::HostKey {
                                host: "localhost".into(),
                                port: 22,
                                key_type: "test".into(),
                                fingerprint: "fixture".into(),
                                check: HostKeyStatus::Unknown,
                            },
                        ),
                    ] {
                        let edit = matches!(kind, Kind::Edit(_));
                        let settings = matches!(kind, Kind::Settings);
                        view.update_in(cx, |v, w, cx| v.dialog(kind, w, cx))
                            .unwrap();
                        Timer::after(Duration::from_millis(130)).await;
                        if settings || edit {
                            for page in 1..if settings {
                                dialogs::panels::SETTINGS_PAGES
                            } else {
                                6
                            } {
                                view.update_in(cx, |v, _, cx| {
                                    v.modal.as_mut().unwrap().page = page;
                                    cx.notify()
                                })
                                .unwrap();
                                Timer::after(Duration::from_millis(85)).await;
                            }
                        }
                        view.update_in(cx, |v, w, cx| {
                            if edit {
                                v.submit(w, cx);
                                assert_eq!(v.servers.servers.len(), 1);
                            } else {
                                v.dismiss(w, cx);
                            }
                        })
                        .unwrap();
                    }
                    view.update_in(cx, |v, w, cx| {
                        v.exercise_activity(w, cx);
                        v.exercise_editor(w, cx);
                    })
                    .unwrap();
                    for page in [4, 1, 2, 3] {
                        view.update_in(cx, |v, _, cx| {
                            v.modal.as_mut().unwrap().page = page;
                            cx.notify()
                        })
                        .unwrap();
                        Timer::after(Duration::from_millis(110)).await;
                    }
                    view.update_in(cx, |v, w, cx| {
                        v.verify_editor(w, cx);
                        let p = buckets::Profile {
                            name: "Fixture".into(),
                            bucket: "s3.ru-6.storage.selcloud.ru".into(),
                            region: "ru-6".into(),
                            ..Default::default()
                        };
                        let k = buckets::Keys(
                            "fixture-access".to_owned().into(),
                            "fixture-secret".to_owned().into(),
                            "fixture-token".to_owned().into(),
                        );
                        let profile = buckets::change(&v.core, None, Some(p), Some(&k))
                            .unwrap()
                            .remove(0);
                        v.s3_form(profile, w, cx)
                    })
                    .unwrap();
                    for _ in 0..50 {
                        Timer::after(Duration::from_millis(40)).await;
                        if view.update_in(cx, |v, _, cx| v.s3_keys_ready(cx)).unwrap() {
                            break;
                        }
                    }
                    view.update_in(cx, |v, w, cx| {
                        assert!(v.s3_keys_ready(cx));
                        v.dismiss(w, cx);
                        v.patch("restoreTabs", "always");
                        v.snapshot_tabs(true);
                        v.close(v.active.unwrap(), w, cx);
                        v.restore_tabs(w, cx);
                        assert!(v.current().unwrap().pending_target.is_some());
                        v.close(v.active.unwrap(), w, cx);
                        v.exercise_bucket_activity(w, cx);
                        v.smoke = false;
                        w.on_next_frame(|_, cx| {
                            println!("GPUI_SMOKE_OK");
                            cx.quit()
                        });
                    })
                    .unwrap();
                })
                .detach();
            }

            Message::Reachability(check) => self.overview.receive(check),
            Message::Probe(epoch, id, probe) => {
                if epoch == self.epoch
                    && let Some(t) = self.tabs.iter_mut().find(|t| t.id == id)
                {
                    if probe != monitor::Probe::Linux {
                        self.metrics.retain(|id| id != t.id);
                    }
                    let message = probe.message(self.english);
                    if !t.log.back().is_some_and(|s| s.ends_with(message)) {
                        connections::record(t, message);
                    }
                }
            }
            Message::Metrics(epoch, id, data) => {
                if epoch == self.epoch
                    && self.tabs.iter().any(|t| t.id == id && t.status == SessionStatus::Connected)
                {
                    self.metrics.update(id, *data);
                }
            }
            Message::Editors(editors) => self.editors = editors,
            Message::EditsChanged => cx.notify(),
            Message::EditReady(req, id) => self.launch_file_editor(req, id),
            Message::EditPrompt(req) => {
                self.edit_prompts.push_back(req);
                self.next_edit_prompt(w, cx);
            }
            Message::Fonts(fonts) => {
                self.terminal_font = fonts::resolve(Some(&fonts), &self.terminal_font).to_owned();
                self.fonts = fonts
            }
            Message::Shells(shells) => {
                self.shells = shells;
                for dir in self.launch_dirs.take().unwrap_or_default() {
                    self.connect_in(None, None, Some(&dir), w, cx);
                }
            }
            Message::Notice(s) => {
                self.notice = s;
                self.servers = self.core.store.snapshot();
            }
            #[cfg(windows)]
            Message::Upload(id, seq, dir, paths) => {
                if self.active == Some(id) && self.file_request == seq && self.modal.is_none() {
                    if self.current().is_some_and(|t| t.bucket.is_some()) {
                        self.s3_drop(dir, paths, w, cx);
                    } else if let Some(f) = self.files.as_ref().filter(|f| !f.busy) {
                        self.request_files(f.path.clone(), None, Some((dir, paths)));
                    }
                    cx.notify();
                }
            }
            Message::Files(id, seq, result) => {
                if self.active != Some(id) || seq != self.file_request {
                    return;
                }
                if let Some(f) = &mut self.files {
                    f.busy = false;
                    match result {
                        Ok((p, entries)) => {
                            if f.last_error.take().as_deref() == Some(self.notice.as_str()) {
                                self.notice.clear();
                            }
                            self.location
                                .update(cx, |field, cx| field.set_value(p.clone(), w, cx));
                            if f.path != p {
                                f.scroll.set_offset(point(px(0.), px(0.)));
                            }
                            if f.path != p
                                || !entries.iter().any(|e| Some(&e.name) == f.selected.as_ref())
                            {
                                f.selected = None;
                            }
                            f.path = p;
                            f.entries = entries
                        }
                        Err(e) => {
                            self.notice = e.to_string();
                            f.last_error = Some(self.notice.clone());
                        }
                    }
                }
            }
            Message::Frame(token) => {
                let Some(tab) = self.tabs.iter().find(|t| t.token == token) else {
                    return;
                };
                let mut term = tab.term.lock().unwrap();
                term.pending_output = false;
                let bytes = term.replies();
                if !bytes.is_empty() {
                    let _ = self.core.sessions.write(tab.id, bytes);
                }
                if self.active != Some(tab.id) {
                    return;
                }
            }
            Message::Event(token, e) => {
                let Some(t) = self.tabs.iter_mut().find(|t| t.token == token) else {
                    return;
                };
                match e {
                    SessionEvent::Status {
                        status,
                        message,
                        retryable,
                        ..
                    } => {
                        if self.smoke && matches!(status, SessionStatus::Connected) {
                            w.on_next_frame(|w, cx| {
                                for key in [
                                    "e", "c", "h", "o", "space", "g", "p", "u", "i", "7", "4",
                                    "enter",
                                ] {
                                    w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                                }
                            });
                        }
                        let policy = connections::policy(&self.options.value, t);
                        connections::log_state(t, status, self.english);
                        if connections::transition(t, status, retryable, &policy) && policy.notify {
                            self.hub.notify(w, policy.sound, true);
                        }
                        if status != SessionStatus::Connected {
                            self.metrics.retain(|id| id != t.id);
                        }
                        self.hub.dirty = true;
                        t.status = status;
                        if status == SessionStatus::Connected && self.active == Some(t.id) {
                            self.notice.clear();
                        }
                        if matches!(status, SessionStatus::Closed | SessionStatus::Disconnected) {
                            self.edits.disconnected(t.id);
                            self.edit_prompts.retain(|r| r.session != t.id);
                            self.integration.failed(
                                t.id,
                                message.clone().unwrap_or_else(|| "Disconnected".into()),
                            );
                            if status == SessionStatus::Closed {
                                self.integration.controller.local.close(t.id);
                                self.integration.controller.close_ssh_tab(t.id)
                            }
                        }
                        if let Some(s) = message {
                            t.link.reason = s.clone();
                            if self.active == Some(t.id) {
                                self.notice = s.clone()
                            }
                            connections::record(t, s);
                        }
                        if self.active == Some(t.id) {
                            let auto =
                                self.auto_files && t.remote && t.status == SessionStatus::Connected;
                            if t.status != SessionStatus::Connected {
                                self.files = None;
                            }
                            if auto {
                                self.show_files()
                            }
                            self.monitor_active()
                        } else if self.active.is_none() {
                            self.monitor_active();
                        }
                    }
                    SessionEvent::Log { message, .. } => {
                        connections::record(t, message);
                        return;
                    }
                    SessionEvent::Forwards { forwards } => t.forwards = forwards,
                    SessionEvent::Prompt { id, prompt } => {
                        self.hub.dirty = true;
                        if t.link.quiet && !matches!(prompt, Prompt::Sudo { .. }) {
                            t.link.requires_login = true;
                            let _ = self.core.sessions.answer(id, PromptReply::Cancel);
                        } else {
                            self.pending.push_back((t.id, id, prompt))
                        }
                    }
                    SessionEvent::PromptClosed { id } => {
                        self.pending.retain(|p| p.1 != id);
                        if self
                            .modal
                            .as_ref()
                            .is_some_and(|m| m.prompt_id() == Some(id))
                        {
                            self.modal = None;
                            w.focus(&self.focus);
                        }
                    }
                }
                self.next_prompt(w, cx);
            }
        }
        cx.notify()
    }
}
pub fn run() -> anyhow::Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|a| a == "--verify-update") {
        let result = (|| -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
            if args.len() != 3 {
                return Err("Usage: --verify-update <manifest.json> <installer.exe>".into());
            }
            let release = serde_json::from_slice(&std::fs::read(&args[1])?)?;
            updates::verify(
                &std::fs::read(&args[2])?,
                &release,
                env!("NEXSSH_UPDATER_PUBLIC_KEY"),
            )
        })();
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(windows)]
    if let Some(code) = explorer::command(&args) {
        std::process::exit(code);
    }

    if matches!(args.first().map(String::as_str), Some("mcp" | "--mcp")) {
        std::process::exit(agents::run_bridge())
    }
    // Use the system locale until the saved UI language becomes available.
    if let Some(lang) = nexssh_core::i18n::Lang::from_tag(i18n::resolve("system")) {
        nexssh_core::i18n::set_language(lang);
    }
    let smoke = args.iter().any(|a| a == "--smoke");
    let temp = smoke.then(tempfile::tempdir).transpose()?;
    let dir = temp
        .as_ref()
        .map(|d| d.path().to_owned())
        .or_else(nexssh_core::default_data_dir)
        .ok_or_else(|| anyhow::anyhow!(ui("gpui.noData")))?;
    let launch = launch::Request::parse(args.into_iter().filter(|a|a!="--no-native").collect())?;
    let runtime = tokio::runtime::Runtime::new()?;
    #[cfg(windows)]
    let listener = if smoke {
        None
    } else {
        let Some(pipe) = runtime.block_on(launch::claim(&dir, &launch))? else {
            return Ok(());
        };
        Some(pipe)
    };
    if !smoke {
        logger::init();
        log::info!("NexSSH GPUI {}", env!("CARGO_PKG_VERSION"));
    }
    let core = Arc::new(if smoke {
        Core::with_secrets(dir, nexssh_core::secrets::Secrets::in_memory())?
    } else {
        Core::open(dir)?
    });
    let background = cfg!(windows)
        && launch.autostart
        && settings::Settings::load(&core.data_dir)
            .is_ok_and(|s| matches!(s.text("startupMode"), "minimized" | "tray"));
    Application::new().with_assets(Assets).run(move |cx| {
        gpui_component::init(cx);
        cx.text_system()
            .add_fonts(vec![Cow::Borrowed(
                include_bytes!("../assets/fonts/JetBrainsMono.ttf").as_slice(),
            )])
            .unwrap();
        let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
        cx.open_window(
            WindowOptions {
                show: !background,
                focus: !background,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(720.), px(480.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("NexSSH".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            |w, cx| {
                let view = cx.new(|cx| {
                    let client = Client::new(core, smoke, runtime, launch, w, cx);
                    #[cfg(windows)]
                    if background {
                        let tray = client.options.text("startupMode") == "tray"
                            && client.tray_available
                            && window_frame::hide(w, client.english);
                        if !tray {
                            window_frame::show_minimized(w);
                        }
                    }
                    #[cfg(windows)]
                    if let Some(pipe) = listener {
                        client
                            .runtime
                            .spawn(launch::listen(pipe, client.tx.clone()));
                    }
                    client
                });
                cx.new(|cx| Root::new(view, w, cx))
            },
        )
        .unwrap();
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        if !background {
            cx.activate(true);
        }
    });
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::{Arc, AssetSource, Assets, EventSink, Message, Mutex, Sink, Terminal, terminal};
    #[test]
    fn gpui_keys_match_the_pty_protocol() {
        use terminal::encode_key;
        assert_eq!(encode_key("up", "", false, false, false, true), b"\x1bOA");
        assert_eq!(
            encode_key("left", "", true, false, true, false),
            b"\x1b[1;6D"
        );
        assert_eq!(
            encode_key("f12", "", false, false, false, false),
            b"\x1b[24~"
        );
        assert_eq!(encode_key("c", "c", true, false, false, false), [3]);
        assert_eq!(encode_key("tab", "", false, false, true, false), b"\x1b[Z");
        assert_eq!(
            encode_key("a", "ф", false, false, false, false),
            "ф".as_bytes()
        );
    }
    #[test]
    fn window_assets_are_embedded() {
        for name in [
            "server", "sidebar", "terminal", "winMin", "winMax", "winClose", "settings", "folder",
            "import",
        ] {
            let data = Assets.load(&format!("nex/{name}.svg")).unwrap().unwrap();
            assert!(data.starts_with(b"<svg "));
        }
        assert!(
            Assets
                .load("nex/logo.png")
                .unwrap()
                .unwrap()
                .starts_with(b"\x89PNG")
        );
    }
    #[test]
    fn output_wakeups_coalesce_without_losing_replies() {
        let (tx, rx) = async_channel::unbounded();
        let term = Arc::new(Mutex::new(Terminal::new(4, 20)));
        let sink = Sink {
            seen: Default::default(),
            separator: None,
            token: 1,
            term: term.clone(),
            tx,
        };
        sink.output(b"abc".to_vec());
        sink.output(b"\x1b[6n".to_vec());
        assert!(matches!(rx.try_recv(), Ok(Message::Frame(1))));
        assert!(rx.is_empty());
        let mut t = term.lock().unwrap();
        assert_eq!(t.replies(), b"\x1b[1;4R");
        assert_eq!(t.parser.screen().contents(), "abc");
    }
}
