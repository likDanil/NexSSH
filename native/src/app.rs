mod activity;
mod detection;
mod navigation;
use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use nexssh_core::{
    Core, Destination, EventSink, Prompt, PtySize, Server, SessionEvent, SessionId, SessionStatus,
};
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};

use crate::{
    AppWindow, ServerRow, TabRow, i18n, prompts,
    secure_tunnel::{self, Action as TunnelAction},
    services::{self, ServiceEvent},
    settings::Settings,
    settings_schema,
    terminal::{self, Terminal},
};

type SharedTerminal = Arc<Mutex<Terminal>>;

struct Sink {
    window: slint::Weak<AppWindow>,
    token: u64,
    terminal: SharedTerminal,
    events: mpsc::Sender<(u64, SessionEvent)>,
}

impl EventSink for Sink {
    fn event(&self, event: SessionEvent) {
        let _ = self.events.send((self.token, event));
    }
    fn output(&self, data: Vec<u8>) {
        // Keep raw output off the UI queue: memory is bounded by the parser's scrollback.
        let mut terminal = self.terminal.lock().unwrap();
        let wake = !terminal.dirty;
        terminal.process(&data);
        drop(terminal);
        // Only the first packet of a pending frame wakes the event loop.
        if wake {
            let _ = self
                .window
                .upgrade_in_event_loop(|ui| ui.window().request_redraw());
        }
    }
}

fn present_terminal(ui: &AppWindow, mut terminal: std::sync::MutexGuard<'_, Terminal>) {
    if terminal.dirty {
        let cells = terminal.frame();
        let screen = terminal.parser.screen();
        let (row, col) = screen.cursor_position();
        let hidden = screen.hide_cursor();
        let offset = screen.scrollback();

        let character: slint::SharedString = screen
            .cell(row, col)
            .map_or("", |cell| cell.contents())
            .into();
        drop(terminal);
        terminal::present(ui, cells);
        ui.set_cursor_row(row.into());
        ui.set_cursor_col(col.into());
        ui.set_cursor_character(character);
        ui.set_cursor_visible(!hidden && offset == 0);
        ui.set_scrollback(offset as i32);
    }
}

struct Tab {
    token: u64,
    id: SessionId,
    title: String,
    address: String,
    local: bool,
    agent_commands_hidden: bool,
    local_shell: Option<nexssh_core::LocalCommand>,
    server_id: Option<String>,
    status: SessionStatus,
    message: String,
    terminal: SharedTerminal,
    prompts: VecDeque<(u64, Prompt)>,
    saved_target: serde_json::Value,
    pending: Option<Target>,
}

enum Target {
    Ssh(Box<Server>),
    Local {
        command: nexssh_core::LocalCommand,
        title: String,
    },
}

enum Dialog {
    Auth {
        token: u64,
        id: u64,
    },
    Paste {
        session: SessionId,
        text: String,
    },
    Restore {
        backup: Box<nexssh_core::backup::Backup>,
    },
    Agent {
        id: u64,
    },
    RenewToken,
    InstallUpdate,
    RestartRenderer,
    RestoreTabs,
    DeleteServer {
        id: String,
        name: String,
    },
    File {
        session: SessionId,
        action: String,
        path: String,
    },
    StopEdit {
        id: u64,
    },
}

struct App {
    hub: activity::Hub,
    core: Arc<Core>,
    settings: Settings,
    services: services::Services,
    agents: crate::agents_ui::AgentUi,
    tunnel: secure_tunnel::Tunnel,
    files: crate::files::Files,
    metrics: crate::metrics::Monitor,
    server_editor: crate::server_editor::Editor,
    startup_cwd: Option<std::path::PathBuf>,
    runtime: tokio::runtime::Runtime,
    events: mpsc::Receiver<(u64, SessionEvent)>,
    sender: mpsc::Sender<(u64, SessionEvent)>,
    tabs: Vec<Tab>,
    active: Option<usize>,
    next_token: u64,
    filter: String,
    collapsed: HashSet<String>,
    dialog: Option<Dialog>,
    tabs_dirty: bool,
    restart_requested: bool,
}

impl App {
    fn connect_server(&mut self, ui: &AppWindow, server: Server, new_session: bool) {
        if !new_session
            && let Some(index) = self
                .tabs
                .iter()
                .position(|t| t.server_id.as_deref() == Some(&server.id))
        {
            self.select(ui, index);
        } else {
            report(ui, self.open(ui, Some(server)));
        }
    }

    fn server_action(&mut self, ui: &AppWindow, action: &str, id: &str) {
        let lang = i18n::resolve(self.settings.text("language"));
        match action {
            "new" | "edit" => {
                let existing = if action == "edit" {
                    let Some(server) = self.core.store.get(id) else {
                        return;
                    };
                    Some(server)
                } else {
                    None
                };
                ui.set_settings_agents_enabled(self.settings.boolean("agentsEnabled"));
                ui.set_settings_keychain_ok(self.services.keychain_available);
                self.server_editor
                    .show(ui, Arc::clone(&self.core), existing, lang);
            }
            "cancel" => {
                if !ui.get_server_busy() {
                    self.server_editor.cancel(ui);
                    ui.invoke_close_overlay();
                }
            }
            "connect" | "new-session" => {
                if let Some(server) = self.core.store.get(id) {
                    self.connect_server(ui, server, action == "new-session");
                }
            }
            "duplicate" => {
                if let Some(mut server) = self.core.store.get(id) {
                    server.id.clear();
                    server.alias = None;
                    server.last_used = None;
                    server.name = i18n::tr("server.copyName", lang).replace("{name}", &server.name);
                    self.server_editor.duplicate(Arc::clone(&self.core), server);
                }
            }
            "copy-address" => {
                if let Some(server) = self.core.store.get(id) {
                    self.write_clipboard(ui, &server.destination(), "common.copied");
                }
            }
            "delete" => {
                if ui.get_server_busy() {
                    return;
                }
                if let Some(server) = self.core.store.get(id) {
                    if self.dialog.is_some() {
                        return;
                    }
                    ui.set_prompt_title(
                        i18n::tr("server.deleteTitle", lang)
                            .replace("{name}", &server.name)
                            .into(),
                    );
                    ui.set_prompt_detail(
                        i18n::tr(
                            if self.tabs.iter().any(|t| t.server_id.as_deref() == Some(id)) {
                                "server.deleteMessageOpen"
                            } else {
                                "server.deleteMessage"
                            },
                            lang,
                        )
                        .into(),
                    );
                    ui.set_prompt_accept_label(i18n::tr("common.delete", lang).into());
                    ui.set_prompt_fields(ModelRc::default());
                    ui.set_prompt_auth(false);
                    ui.set_prompt_host_key(false);
                    ui.set_prompt_can_accept(true);
                    ui.set_prompt_visible(true);
                    self.dialog = Some(Dialog::DeleteServer {
                        id: server.id,
                        name: server.name,
                    });
                }
            }
            _ => self
                .server_editor
                .action(ui, Arc::clone(&self.core), action, lang),
        }
    }

    fn server_editor_events(&mut self, ui: &AppWindow) {
        for event in self.server_editor.poll(ui) {
            match event {
                crate::server_editor::Outcome::Saved {
                    server,
                    connect,
                    access_changed,
                } => {
                    if access_changed {
                        self.agents.controller.forget_server(&server.id);
                        self.core.sessions.revoke_server_sudo(Some(&server.id));
                    } else {
                        self.agents.controller.forget_interactive_server(&server.id);
                    }
                    self.servers(ui);
                    if connect {
                        self.connect_server(ui, *server, true);
                    }
                }
                crate::server_editor::Outcome::Deleted { id, name } => {
                    self.agents.controller.forget_server(&id);
                    self.core.sessions.revoke_server_sudo(Some(&id));
                    self.servers(ui);
                    if ui.get_overlay() == "server" && ui.get_server_form().id == id {
                        self.server_editor.cancel(ui);
                        ui.invoke_close_overlay();
                    }
                    if ui.get_notice().is_empty() {
                        ui.set_notice(
                            i18n::tr(
                                "server.deleted",
                                i18n::resolve(self.settings.text("language")),
                            )
                            .replace("{name}", &name)
                            .into(),
                        );
                    }
                }
            }
        }
        if ui.get_overlay() == "server" {
            self.server_editor.derived(
                ui,
                &self.core,
                i18n::resolve(self.settings.text("language")),
            );
        }
    }
    fn refresh_files(&self, ui: &AppWindow) {
        let lang = ui.global::<crate::I18n>().get_language();
        let mut entries = self
            .files
            .entries
            .iter()
            .filter(|entry| {
                self.settings.boolean("filesShowHidden") || !entry.name.starts_with('.')
            })
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| {
            let dir = |entry: &&nexssh_core::sftp::Entry| {
                entry.kind == nexssh_core::sftp::EntryKind::Dir || entry.link_to_dir
            };
            dir(b).cmp(&dir(a)).then_with(|| {
                let order = match self.settings.text("filesSort") {
                    "size" => a.size.cmp(&b.size),
                    "modified" => a.modified.cmp(&b.modified),
                    _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                };
                let order = order.then_with(|| a.name.cmp(&b.name));
                if self.settings.boolean("filesSortDesc") {
                    order.reverse()
                } else {
                    order
                }
            })
        });
        ui.set_file_entries(ModelRc::new(VecModel::from(
            entries
                .into_iter()
                .map(|e| crate::FileRow {
                    name: e.name.as_str().into(),
                    path: nexssh_core::sftp::join(&self.files.path, &e.name).into(),
                    folder: e.kind == nexssh_core::sftp::EntryKind::Dir || e.link_to_dir,
                    link: e.kind == nexssh_core::sftp::EntryKind::Link,
                    detail: e
                        .permissions
                        .as_ref()
                        .map_or_else(|| e.name.clone(), |p| format!("{}\n{p}", e.name))
                        .into(),
                    size: if e.kind == nexssh_core::sftp::EntryKind::Dir || e.link_to_dir {
                        String::new()
                    } else {
                        crate::files::format_size(e.size, &lang)
                    }
                    .into(),
                    modified: crate::files::format_date(e.modified, &lang).into(),
                })
                .collect::<Vec<_>>(),
        )));
        ui.set_files_hidden(self.settings.boolean("filesShowHidden"));
        ui.set_files_sort(self.settings.text("filesSort").into());
        ui.set_files_sort_descending(self.settings.boolean("filesSortDesc"));
        let root = self
            .active()
            .and_then(|t| t.server_id.as_deref())
            .and_then(|id| self.core.store.get(id))
            .and_then(|s| s.sftp_root);
        ui.set_files_start_folder(root.is_some_and(|p| {
            p == self.files.path
                || (!p.is_empty()
                    && p == self.files.initial_source
                    && self.files.path == self.files.initial_path)
        }));
        let editor = self
            .services
            .editors
            .iter()
            .find(|(id, _)| id == self.settings.text("editor"))
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| i18n::tr("edit.defaultProgram", &lang));
        ui.set_file_editor_label(
            i18n::tr("files.editIn", &lang)
                .replace("{editor}", &editor)
                .into(),
        );
        self.refresh_edits(ui);
    }
    fn refresh_edits(&self, ui: &AppWindow) {
        use nexssh_core::edit::EditState;
        let lang = ui.global::<crate::I18n>().get_language();
        ui.set_file_edits(ModelRc::new(VecModel::from(
            self.files
                .editing
                .iter()
                .filter(|e| e.session_id == self.files.session)
                .map(|edit| {
                    let key = match edit.state {
                        EditState::Synced => "edit.opened",
                        EditState::Uploading => "edit.uploading",
                        EditState::Conflict => "edit.conflict",
                        EditState::Denied => {
                            if edit.needs_password {
                                "edit.needsPassword"
                            } else {
                                "edit.denied"
                            }
                        }
                        EditState::Waiting => "edit.waiting",
                        EditState::Failed => "edit.failed",
                    };
                    crate::EditRow {
                        id: edit.id.to_string().into(),
                        name: edit.name.as_str().into(),
                        status: i18n::tr(key, &lang).into(),
                        conflict: edit.state == EditState::Conflict,
                        failed: edit.state == EditState::Failed,
                        error: edit.error.clone().unwrap_or_default().into(),
                    }
                })
                .collect::<Vec<_>>(),
        )));
    }
    fn file_action(&mut self, ui: &AppWindow, key: &str, path: &str) {
        if key == "close" {
            ui.set_files_open(false);
            self.settings.set_value("filesOpen", false.into());
            return;
        }
        match key {
            "cancel" => {
                self.files.cancel();
                return;
            }
            "sort" => {
                let descending = if self.settings.text("filesSort") == path {
                    !self.settings.boolean("filesSortDesc")
                } else {
                    path != "name"
                };
                self.patch_setting(ui, "filesSort", path);
                self.patch_setting(
                    ui,
                    "filesSortDesc",
                    if descending { "true" } else { "false" },
                );
                return;
            }
            "copy-path" => {
                self.write_clipboard(ui, path, "common.copied");
                return;
            }
            "clear-transfer" => {
                if !self.files.transferring {
                    ui.set_file_transfer("".into());
                }
                return;
            }
            "reveal-transfer" => {
                if let Some(path) = self.files.transfer_local.as_ref() {
                    self.services.open(path.parent().unwrap_or(path).to_owned());
                }
                return;
            }
            "edit-again" | "edit-reveal" | "edit-stop" => {
                if let Some(edit) = self.files.editing.iter().find(|e| e.id.to_string() == path) {
                    if key == "edit-again" {
                        let local = std::path::PathBuf::from(&edit.local_path);
                        let settings = self.settings.value.clone();
                        self.services.job(move || {
                            crate::editor::launch(&settings, &local)?;
                            Ok(None)
                        });
                    } else if key == "edit-reveal" {
                        let path = std::path::Path::new(&edit.local_path);
                        self.services.open(path.parent().unwrap_or(path).to_owned());
                    } else if edit.state == nexssh_core::edit::EditState::Synced {
                        self.files.edits.stop(edit.id);
                    } else if self.dialog.is_none() {
                        let lang = ui.global::<crate::I18n>().get_language();
                        ui.set_prompt_title(
                            i18n::tr("edit.stopTitle", &lang)
                                .replace("{name}", &edit.name)
                                .into(),
                        );
                        ui.set_prompt_detail(i18n::tr("edit.stopUnsent", &lang).into());
                        ui.set_prompt_fields(ModelRc::default());
                        ui.set_prompt_accept_label(i18n::tr("edit.stop", &lang).into());
                        ui.set_prompt_auth(false);
                        ui.set_prompt_visible(true);
                        self.dialog = Some(Dialog::StopEdit { id: edit.id });
                    }
                }
                return;
            }
            _ => {}
        }
        let Some(tab) = self
            .active()
            .filter(|t| !t.local && t.status == SessionStatus::Connected)
        else {
            ui.set_notice(
                i18n::tr(
                    "files.notConnected",
                    i18n::resolve(self.settings.text("language")),
                )
                .into(),
            );
            return;
        };
        let session = tab.id;
        if self.files.session != session && !["toggle", "list", "up", "home"].contains(&key) {
            return;
        }
        let initial_path = tab
            .server_id
            .as_deref()
            .and_then(|id| self.core.store.get(id))
            .and_then(|s| s.sftp_root)
            .unwrap_or_default();
        match key {
            "toggle" => {
                ui.set_files_open(!ui.get_files_open());
                self.settings
                    .set_value("filesOpen", ui.get_files_open().into());
                if ui.get_files_open() {
                    ui.set_files_error("".into());
                    ui.set_files_loading(true);
                    self.files.list(
                        Arc::clone(&self.core),
                        &self.runtime,
                        session,
                        if self.files.session == session {
                            self.files.path.clone()
                        } else {
                            initial_path
                        },
                    );
                }
            }
            "list" | "up" | "home" => {
                let path = if key == "up" {
                    self.files
                        .path
                        .rsplit_once('/')
                        .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p })
                        .to_owned()
                } else if key == "home" {
                    String::new()
                } else {
                    path.to_owned()
                };
                ui.set_files_loading(true);
                ui.set_files_error("".into());
                self.files
                    .list(Arc::clone(&self.core), &self.runtime, session, path);
            }
            "open" => {
                let Some(entry) = self
                    .files
                    .entries
                    .iter()
                    .find(|e| nexssh_core::sftp::join(&self.files.path, &e.name) == path)
                else {
                    return;
                };
                if entry.kind == nexssh_core::sftp::EntryKind::Dir || entry.link_to_dir {
                    self.file_action(ui, "list", path);
                } else {
                    self.file_action(
                        ui,
                        if self.settings.text("filesDoubleClick") == "edit" {
                            "edit"
                        } else {
                            "download"
                        },
                        path,
                    );
                }
            }
            #[cfg(windows)]
            "drag-out" => {
                if !self.files.transferring
                    && self
                        .files
                        .entries
                        .iter()
                        .any(|entry| nexssh_core::sftp::join(&self.files.path, &entry.name) == path)
                {
                    match self.files.drag_out(
                        ui,
                        Arc::clone(&self.core),
                        &self.runtime,
                        path.into(),
                    ) {
                        Ok(()) => {
                            self.prepare_file_transfer(ui, true, nexssh_core::sftp::base_name(path))
                        }
                        Err(error) => ui.set_notice(error.into()),
                    }
                }
            }
            "download" | "upload" | "upload-folder" => {
                if self.files.transferring {
                    return;
                }
                self.prepare_file_transfer(
                    ui,
                    key == "download",
                    if key == "download" {
                        nexssh_core::sftp::base_name(path)
                    } else {
                        i18n::tr(
                            if key == "upload-folder" {
                                "files.uploadFolder"
                            } else {
                                "files.uploadFiles"
                            },
                            &ui.global::<crate::I18n>().get_language(),
                        )
                    },
                );
                if key == "download" {
                    self.files
                        .download(Arc::clone(&self.core), &self.runtime, path.into());
                } else {
                    self.files.upload(
                        Arc::clone(&self.core),
                        &self.runtime,
                        key == "upload-folder",
                    );
                }
            }
            "mkdir" | "new-file" | "rename" | "delete" | "chmod" => {
                self.file_prompt(ui, session, key, path)
            }
            "open-terminal" => {
                if path.chars().any(char::is_control) {
                    ui.set_notice(
                        i18n::tr("files.cdUnsafe", &ui.global::<crate::I18n>().get_language())
                            .into(),
                    );
                    return;
                }
                report(
                    ui,
                    self.core.sessions.write(
                        session,
                        format!("cd -- '{}'\r", path.replace('\'', "'\\''")).into_bytes(),
                    ),
                );
                ui.invoke_focus_terminal();
            }
            "start-folder" => {
                if let Some(mut server) = self
                    .active()
                    .and_then(|t| t.server_id.as_deref())
                    .and_then(|id| self.core.store.get(id))
                {
                    let clear = ui.get_files_start_folder() && path == self.files.path;
                    server.sftp_root = if clear { None } else { Some(path.into()) };
                    self.files.initial_path = path.into();
                    self.files.initial_source = path.into();
                    report(ui, self.core.store.save_server(server));
                    self.refresh_files(ui);
                }
            }
            "edit" => self
                .files
                .edit(&self.runtime, path.into(), self.settings.value.clone()),
            "edit-overwrite" | "edit-reload" => {
                if let Ok(id) = path.parse() {
                    self.files
                        .resolve(&self.runtime, id, key == "edit-overwrite");
                }
            }
            _ => {}
        }
    }
    fn prepare_file_transfer(&self, ui: &AppWindow, download: bool, name: String) {
        ui.set_file_transfer("".into());
        ui.set_file_transfer_active(true);
        ui.set_file_transfer_failed(false);
        ui.set_file_transfer_down(download);
        ui.set_file_transfer_reveal(false);
        ui.set_file_transfer_name(name.into());
        ui.set_file_transfer_progress(-1.0);
        ui.set_file_transfer_pace("".into());
    }

    #[cfg(windows)]
    fn drop_local_files(&mut self, ui: &AppWindow, drops: &mpsc::Receiver<crate::drag::LocalDrop>) {
        let mut batch = drops.try_iter();
        let Some(first) = batch.next() else {
            return;
        };
        // Winit emits one DroppedFile event per item in a shell drop.
        let paths = std::iter::once(first.path)
            .chain(batch.map(|drop| drop.path))
            .collect();
        let dir = ui.invoke_file_drop_target(first.x, first.y);
        if dir.is_empty()
            || self.files.transferring
            || !self.active().is_some_and(|tab| {
                !tab.local && tab.id == self.files.session && tab.status == SessionStatus::Connected
            })
        {
            return;
        }
        let name = i18n::tr(
            "files.uploadFiles",
            &ui.global::<crate::I18n>().get_language(),
        );
        self.prepare_file_transfer(ui, false, name);
        self.files
            .upload_dropped(Arc::clone(&self.core), &self.runtime, dir.into(), paths);
    }

    fn file_prompt(&mut self, ui: &AppWindow, session: SessionId, action: &str, path: &str) {
        if self.dialog.is_some() {
            return;
        }
        let lang = ui.global::<crate::I18n>().get_language();
        let name = nexssh_core::sftp::base_name(path);
        let entry = self
            .files
            .entries
            .iter()
            .find(|e| nexssh_core::sftp::join(&self.files.path, &e.name) == path);
        if ["rename", "chmod", "delete"].contains(&action) && entry.is_none() {
            return;
        }
        let title = match action {
            "mkdir" => "files.newFolderTitle",
            "new-file" => "files.newFileTitle",
            "rename" => "files.renameTitle",
            "chmod" => "files.permissionsTitle",
            _ => "files.deleteTitle",
        };
        ui.set_prompt_title(i18n::tr(title, &lang).replace("{name}", &name).into());
        ui.set_prompt_detail(
            if action == "delete" {
                i18n::tr(
                    if entry.is_some_and(|e| e.kind == nexssh_core::sftp::EntryKind::Dir) {
                        "files.deleteFolderMessage"
                    } else {
                        "files.deleteFileMessage"
                    },
                    &lang,
                )
            } else {
                path.into()
            }
            .into(),
        );
        ui.set_prompt_accept_label(
            i18n::tr(
                match action {
                    "rename" => "files.renameAction",
                    "chmod" => "files.apply",
                    "delete" => "common.delete",
                    _ => "files.create",
                },
                &lang,
            )
            .into(),
        );
        let fields = if action == "delete" {
            vec![]
        } else {
            vec![crate::PromptField {
                label: i18n::tr(
                    if action == "chmod" {
                        "files.numeric"
                    } else {
                        "files.name"
                    },
                    &lang,
                )
                .into(),
                secret: false,
                value: match action {
                    "rename" => name.into(),
                    "chmod" => {
                        format!("{:03o}", entry.and_then(|e| e.mode).unwrap_or(0o644)).into()
                    }
                    _ => "".into(),
                },
            }]
        };
        ui.set_prompt_fields(ModelRc::new(VecModel::from(fields)));
        ui.set_prompt_auth(false);
        ui.set_prompt_host_key(false);
        ui.set_prompt_can_accept(true);
        ui.set_prompt_visible(true);
        self.dialog = Some(Dialog::File {
            session,
            action: action.into(),
            path: path.into(),
        });
    }
    fn file_events(&mut self, ui: &AppWindow) {
        while let Ok(event) = self.files.receiver.try_recv() {
            match event {
                crate::files::Event::Listing {
                    generation,
                    path,
                    result,
                } => {
                    if generation != self.files.generation {
                        continue;
                    }
                    ui.set_files_loading(false);
                    self.files.path = path;
                    ui.set_files_path(self.files.path.as_str().into());
                    match result {
                        Ok(entries) => {
                            self.files.entries = entries;
                            if self.files.initial_path.is_empty() {
                                self.files.initial_path = self.files.path.clone();
                            }
                        }
                        Err(error) => {
                            self.files.entries.clear();
                            ui.set_files_error(error.into());
                        }
                    };
                    self.refresh_files(ui);
                }
                crate::files::Event::Message(message) => {
                    if !message.is_empty() {
                        ui.set_notice(message.into());
                    }
                }
                crate::files::Event::TransferStarted(name) => {
                    self.files.transfer_started = std::time::Instant::now();
                    self.files.transfer_local = None;
                    ui.set_file_transfer_name(name.into());
                    ui.set_file_transfer_active(true);
                    ui.set_file_transfer("0%".into());
                }
                crate::files::Event::Transfer { done, total } => {
                    let lang = ui.global::<crate::I18n>().get_language();
                    let ratio = if total > 0 {
                        (done as f64 / total as f64).clamp(0.0, 1.0)
                    } else {
                        -1.0
                    };
                    ui.set_file_transfer_progress(ratio as f32);
                    ui.set_file_transfer(
                        if total > 0 {
                            format!("{:.0}%", ratio * 100.0)
                        } else {
                            crate::files::format_size(done, &lang)
                        }
                        .into(),
                    );
                    let elapsed = self.files.transfer_started.elapsed().as_secs_f64();
                    if elapsed > 0.2 {
                        ui.set_file_transfer_pace(
                            i18n::tr("files.speed", &lang)
                                .replace(
                                    "{size}",
                                    &crate::files::format_size(
                                        (done as f64 / elapsed) as u64,
                                        &lang,
                                    ),
                                )
                                .into(),
                        );
                    }
                }
                crate::files::Event::Finished {
                    session,
                    result,
                    cancelled,
                    copy_out,
                } => {
                    self.files.transferring = false;
                    ui.set_file_transfer_active(false);
                    let lang = ui.global::<crate::I18n>().get_language();
                    match result {
                        Ok(path) if path.is_empty() => ui.set_file_transfer("".into()),
                        Ok(path) => {
                            ui.set_file_transfer(i18n::tr("files.done", &lang).into());
                            if ui.get_file_transfer_down() && !copy_out {
                                self.files.transfer_local = Some(path.into());
                                ui.set_file_transfer_reveal(true);
                            }
                        }
                        Err(error) => {
                            ui.set_file_transfer(
                                i18n::tr(
                                    if cancelled {
                                        "files.cancelled"
                                    } else {
                                        "files.failed"
                                    },
                                    &lang,
                                )
                                .into(),
                            );
                            ui.set_file_transfer_failed(!cancelled);
                            if !cancelled {
                                ui.set_notice(error.into());
                            }
                        }
                    }
                    if !ui.get_file_transfer_down()
                        && ui.get_files_open()
                        && session == self.files.session
                    {
                        let path = self.files.path.clone();
                        self.file_action(ui, "list", &path);
                    }
                }
                crate::files::Event::Changed { session, result } => {
                    if let Err(error) = result {
                        ui.set_notice(error.into());
                    }
                    if session == self.files.session && ui.get_files_open() {
                        let path = self.files.path.clone();
                        self.file_action(ui, "list", &path);
                    }
                }
                crate::files::Event::Edits(list) => {
                    self.files.editing = list;
                    self.refresh_edits(ui);
                }
            }
        }
        if ui.get_files_open()
            && let Some(tab) = self
                .active()
                .filter(|t| !t.local && t.status == SessionStatus::Connected)
            && self.files.session != tab.id
        {
            let session = tab.id;
            let initial_path = tab
                .server_id
                .as_deref()
                .and_then(|id| self.core.store.get(id))
                .and_then(|s| s.sftp_root)
                .unwrap_or_default();
            ui.set_files_loading(true);
            ui.set_files_error("".into());
            ui.set_files_path("".into());
            ui.set_file_entries(ModelRc::default());
            self.files
                .list(Arc::clone(&self.core), &self.runtime, session, initial_path);
        }
    }
    fn snapshot_tabs(&mut self, reopen: bool) {
        let saved = if reopen {
            serde_json::json!({"active":self.active.map_or(-1,|i|i as i32),"tabs":self.tabs.iter().map(|t|serde_json::json!({"kind":if t.local {"local"}else{"ssh"},"target":t.saved_target,"title":t.title,"subtitle":""})).collect::<Vec<_>>()})
        } else {
            serde_json::Value::Null
        };
        self.settings.set_value("lastTabs", saved);
    }
    fn request_close(&mut self, ui: &AppWindow) {
        match self.settings.text("closeAction") {
            "tray" if ui.get_tray_available() => {
                self.settings.capture_window(ui);
                report(ui, ui.hide());
            }
            "quit" => self.decide_close(
                ui,
                "quit",
                false,
                self.settings.text("restoreTabs") == "always",
            ),
            _ => {
                ui.set_close_reopen(self.settings.text("restoreTabs") != "never");
                ui.set_overlay("close".into());
            }
        }
    }
    fn decide_close(&mut self, ui: &AppWindow, action: &str, remember: bool, reopen: bool) {
        if action == "quit" && self.guard_close(ui, None, remember, reopen) {
            return;
        }
        self.finish_quit(ui, action, remember, reopen);
    }
    fn finish_quit(&mut self, ui: &AppWindow, action: &str, remember: bool, reopen: bool) {
        self.settings.capture_window(ui);
        if remember {
            self.settings.set_value("closeAction", action.into());
        }
        ui.invoke_close_overlay();
        if action == "tray" && ui.get_tray_available() {
            report(ui, ui.hide());
            return;
        }
        self.snapshot_tabs(match self.settings.text("restoreTabs") {
            "always" => true,
            "never" => false,
            _ => reopen,
        });
        report(ui, self.settings.flush());
        report(ui, slint::quit_event_loop());
    }
    fn reorder_tabs(&mut self, from: usize, slot: usize) {
        if from >= self.tabs.len() || slot > self.tabs.len() || slot == from || slot == from + 1 {
            return;
        }
        let active = self.active().map(|t| t.token);
        let moved = self.tabs.remove(from);
        self.tabs
            .insert(if slot > from { slot - 1 } else { slot }, moved);
        self.active = active.and_then(|key| self.tabs.iter().position(|t| t.token == key));
        self.tabs_dirty = true;
    }

    fn duplicate_tab(&mut self, ui: &AppWindow, index: usize) {
        let Some(t) = self.tabs.get(index) else {
            return;
        };
        let saved = t.saved_target.clone();
        let item = serde_json::json!({
            "target": saved,
            "kind": if t.local { "local" } else { "ssh" },
            "title": t.title,
        });
        let target = self.saved_tab_target(&item);
        if let Some(target) = target {
            self.start(ui, target);
            if let Some(last) = self.tabs.last_mut() {
                last.saved_target = saved;
            }
        } else {
            ui.set_notice(
                i18n::tr(
                    "navigation.missing",
                    i18n::resolve(self.settings.text("language")),
                )
                .into(),
            );
        }
    }

    fn saved_tab_target(&self, item: &serde_json::Value) -> Option<Target> {
        let target = &item["target"];
        if item["kind"] == "ssh" {
            target["serverId"]
                .as_str()
                .and_then(|id| self.core.store.get(id))
                .or_else(|| {
                    target["destination"]
                        .as_str()
                        .and_then(|d| Destination::parse(d).ok())
                        .map(|d| d.to_server())
                })
                .map(|server| Target::Ssh(Box::new(server)))
        } else if let Some(command) = target["local"]["command"].as_str() {
            nexssh_core::LocalCommand::parse(
                command,
                target["local"]["cwd"].as_str().map(std::path::Path::new),
            )
            .ok()
            .map(|command| Target::Local {
                command,
                title: item["title"].as_str().unwrap_or("Terminal").into(),
            })
        } else {
            let profiles = nexssh_core::local::shells();
            let selected = target["local"]["profile"].as_str().unwrap_or("");
            profiles
                .iter()
                .find(|p| p.id == selected)
                .or_else(|| profiles.first())
                .map(|p| Target::Local {
                    command: p.command(target["local"]["cwd"].as_str().map(std::path::Path::new)),
                    title: p.name.clone(),
                })
        }
    }
    fn restore_tabs(&mut self, ui: &AppWindow) {
        let saved = self.settings.value["lastTabs"].clone();
        for item in saved["tabs"].as_array().into_iter().flatten().take(50) {
            let target = &item["target"];
            let pending = self.saved_tab_target(item);
            if let Some(pending) = pending {
                let token = self.next_token;
                self.next_token += 1;
                let (local, server_id) = match &pending {
                    Target::Ssh(s) => (false, Some(s.id.clone())),
                    _ => (true, None),
                };
                let size = size(ui);
                self.tabs.push(Tab {
                    token,
                    id: 0,
                    title: item["title"].as_str().unwrap_or("Terminal").into(),
                    address: target_address(&pending),
                    local,
                    agent_commands_hidden: false,
                    local_shell: None,
                    server_id,
                    status: SessionStatus::Disconnected,
                    message: i18n::tr(
                        "restore.pressEnter",
                        i18n::resolve(self.settings.text("language")),
                    ),
                    terminal: Arc::new(Mutex::new(Terminal::with_scrollback(
                        size.rows as u16,
                        size.cols as u16,
                        self.settings.number("scrollback") as usize,
                    ))),
                    prompts: VecDeque::new(),
                    saved_target: target.clone(),
                    pending: Some(pending),
                });
            }
        }
        let index = saved["active"].as_i64().unwrap_or(-1);
        if index >= 0 && !self.tabs.is_empty() {
            self.select(ui, (index as usize).min(self.tabs.len() - 1));
        }
        self.tabs_dirty = true;
    }
    fn reconnect_active(&mut self, ui: &AppWindow) {
        let Some(index) = self.active else { return };
        if let Some(target) = self.tabs[index].pending.take() {
            self.replace_tab(ui, index, target);
        } else {
            report(ui, self.core.sessions.reconnect(self.tabs[index].id));
        }
    }

    fn replace_tab(&mut self, ui: &AppWindow, index: usize, target: Target) {
        let previous = self.tabs.remove(index);
        self.agents.controller.close_ssh_tab(previous.id);
        self.start(ui, target);
        let tab = self.tabs.pop().unwrap();
        self.tabs.insert(index, tab);
        if !self.hub.background {
            self.select(ui, index);
        }
    }

    fn agent_ssh_tab(
        &mut self,
        ui: &AppWindow,
        server: Server,
        required: Option<SessionId>,
    ) -> Result<u64, String> {
        let existing = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.server_id.as_deref() == Some(&server.id))
            .filter(|(_, tab)| required.is_none_or(|id| tab.id == id))
            .min_by_key(|(_, tab)| match tab.status {
                SessionStatus::Connected => 0,
                SessionStatus::Connecting => 1,
                SessionStatus::Disconnected => 2,
                SessionStatus::Closed => 3,
            });
        let Some((index, tab)) = existing else {
            if required.is_some() {
                return Err("The approved SSH tab was closed.".into());
            }
            self.start(ui, Target::Ssh(Box::new(server)));
            return Ok(self.tabs.last().unwrap().token);
        };
        if matches!(
            tab.status,
            SessionStatus::Connecting | SessionStatus::Connected
        ) {
            return Ok(tab.token);
        }
        if tab.pending.is_some() || tab.status == SessionStatus::Closed {
            if required.is_some() {
                return Err("The approved SSH tab was closed.".into());
            }
            self.replace_tab(ui, index, Target::Ssh(Box::new(server)));
            return Ok(self.tabs[index].token);
        }
        let tab = &mut self.tabs[index];
        let title = server.name.clone();
        let address = server.destination();
        self.core
            .sessions
            .reconnect_ssh(tab.id, server)
            .map_err(|error| error.to_string())?;
        tab.title = title;
        tab.address = address;
        tab.status = SessionStatus::Connecting;
        tab.message = status_text(tab.status).into();
        self.tabs_dirty = true;
        Ok(tab.token)
    }
    fn refresh_agent_commands(&self, ui: &AppWindow) {
        ui.set_agent_commands_hidden(self.active().is_some_and(|tab| tab.agent_commands_hidden));
        ui.set_agent_commands(
            self.active()
                .filter(|_| self.settings.boolean("showAgentCommands"))
                .map(|tab| {
                    self.agents.commands_with_waiting(
                        tab.id,
                        self.settings.text("language"),
                        |id| self.hub.waiting(id),
                    )
                })
                .unwrap_or_default()
                .into(),
        );
    }

    fn set_agent_commands_hidden(&mut self, ui: &AppWindow, hidden: bool) {
        if let Some(tab) = self.active.and_then(|index| self.tabs.get_mut(index)) {
            tab.agent_commands_hidden = hidden;
            ui.set_agent_commands_hidden(hidden);
        }
    }

    fn agent_events(&mut self, ui: &AppWindow) -> bool {
        let mut changed = false;
        for _ in 0..128 {
            let Ok(event) = self.agents.events.try_recv() else {
                break;
            };
            match event {
                crate::agents::Event::Attention => {}
                crate::agents::Event::Status(status) => {
                    let lang = i18n::resolve(self.settings.text("language"));
                    self.agents.summary = if let Some(error) = &status.error {
                        error.clone()
                    } else if status.running {
                        i18n::tr("agents.running", lang).replace("{url}", &status.url)
                    } else if status.enabled {
                        i18n::tr("agents.starting", lang)
                    } else {
                        i18n::tr("editor.agentsOff", lang)
                    };
                    ui.set_agents_activity(
                        status
                            .activity
                            .iter()
                            .map(|a| {
                                format!(
                                    "{} · {} · {:?}\n{}",
                                    a.agent, a.server_name, a.status, a.detail
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n\n")
                            .into(),
                    );
                    self.agents.update_status(*status);
                    changed = true;
                    if ui.get_overlay() == "settings" && ui.get_settings_section() == "agents" {
                        self.refresh_settings(ui);
                    }
                }
                crate::agents::Event::Output {
                    id,
                    stream,
                    bytes,
                    truncated,
                } => {
                    self.agents.append(id, stream, bytes, truncated);
                    changed = true;
                }
                crate::agents::Event::OpenLocal { revision, answer } => {
                    if !answer.is_closed() {
                        self.hub.background = self.background_open(ui);
                        let target = self.agent_local_tab(ui, revision);
                        self.hub.background = false;
                        let _ = answer.send(target);
                    }
                }
                crate::agents::Event::Read(request) => {
                    let server = request["serverId"].as_str().unwrap_or("");
                    let tabs = self
                        .tabs
                        .iter()
                        .filter(|t| t.server_id.as_deref() == Some(server))
                        .collect::<Vec<_>>();
                    let requested = request["tab"].as_u64();
                    let selected = if let Some(index) = requested {
                        tabs.get(index.saturating_sub(1) as usize).copied()
                    } else {
                        self.active()
                            .filter(|t| t.server_id.as_deref() == Some(server))
                            .or_else(|| tabs.last().copied())
                    };
                    let screen = selected.map(|tab| {
                        let terminal = tab.terminal.lock().unwrap();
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
                            tab: tabs.iter().position(|t| t.token == tab.token).unwrap_or(0) as u32
                                + 1,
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
                    self.agents.controller.screen_read(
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
        }
        for open in self.agents.status.opens.clone() {
            if self.agents.opened.contains_key(&open.id) {
                continue;
            }
            if let Some(server) = self
                .core
                .store
                .get(&open.server_id)
                .filter(|server| !server.agents.is_off())
            {
                self.hub.background = self.background_open(ui);
                let result = self.agent_ssh_tab(ui, server, open.tab);
                self.hub.background = false;
                match result {
                    Ok(token) => {
                        self.agents.opened.insert(open.id, token);
                    }
                    Err(error) => self.agents.controller.open_failed(open.id, error),
                }
            } else {
                self.agents
                    .controller
                    .open_failed(open.id, "Server is no longer shared with agents".into());
            }
        }
        self.agents.opened.retain(|id, token| {
            if !self.agents.status.opens.iter().any(|o| o.id == *id) {
                return false;
            }
            if let Some(tab) = self.tabs.iter().find(|t| t.token == *token) {
                if matches!(
                    tab.status,
                    SessionStatus::Disconnected | SessionStatus::Closed
                ) {
                    self.agents.controller.open_failed(*id, tab.message.clone());
                    return false;
                }
            } else {
                self.agents.controller.open_failed(*id, "Tab closed".into());
                return false;
            }
            true
        });
        if let Some(Dialog::Agent { id }) = self.dialog
            && !self.agents.status.requests.iter().any(|r| r.id == id)
        {
            self.dialog = None;
            prompts::clear(ui);
        }
        #[cfg(test)]
        self.queue_requests(ui);
        changed
    }
    fn show_agent_request(&mut self, ui: &AppWindow, request: &crate::agents::Request) {
        let interactive = request.tool == crate::agents::INTERACTIVE_APPROVAL;
        let lang = i18n::resolve(self.settings.text("language"));
        let local = request.tool == crate::agents::local::TOOL;
        let tab_scoped = interactive || local;
        ui.set_prompt_title(format!("{} · {}", request.agent, request.server_name).into());
        ui.set_prompt_detail(
            format!(
                "{}\n{}\n{}",
                if interactive {
                    i18n::tr("agents.interactiveRun", lang)
                } else if local {
                    i18n::tr("agents.localRun", lang)
                } else {
                    request.tool.clone()
                },
                request.detail,
                request.preview.as_deref().unwrap_or("")
            )
            .into(),
        );
        ui.set_prompt_fields(ModelRc::default());
        ui.set_prompt_host_key(false);
        ui.set_prompt_auth(false);
        ui.set_prompt_agent(!tab_scoped);
        ui.set_prompt_tab_approval(tab_scoped);
        ui.set_prompt_tab_can_remember(tab_scoped && request.can_remember);
        ui.set_prompt_tab_remembers_by_name(request.remembers_by_name);
        ui.set_remember_agent(false);
        ui.set_prompt_can_accept(true);
        ui.set_prompt_visible(true);
        self.dialog = Some(Dialog::Agent { id: request.id });
    }
    fn agent_local_tab(
        &mut self,
        ui: &AppWindow,
        revision: u64,
    ) -> Result<crate::agents::local::Target, String> {
        use crate::agents::local::{DISABLED, REVOKED, Target};
        let scope = self.agents.controller.local.scope();
        if !cfg!(windows) || !self.settings.boolean("agentsEnabled") || scope.mode.is_off() {
            return Err(DISABLED.into());
        }
        if revision != scope.revision {
            return Err(REVOKED.into());
        }
        let live_local = |tab: &&Tab| {
            tab.local_shell.is_some()
                && matches!(
                    tab.status,
                    SessionStatus::Connecting | SessionStatus::Connected
                )
        };
        let existing = match scope.tab {
            Some(id) => Some(
                self.tabs
                    .iter()
                    .find(|t| t.id == id)
                    .filter(live_local)
                    .ok_or(REVOKED)?,
            ),
            None => self
                .active()
                .filter(live_local)
                .or_else(|| self.tabs.iter().rev().find(live_local)),
        };
        let tab = if let Some(tab) = existing {
            tab
        } else {
            self.open(ui, None).map_err(|e| e.to_string())?;
            self.tabs
                .last()
                .filter(live_local)
                .ok_or("Could not open the local terminal.")?
        };
        let shell = tab
            .local_shell
            .clone()
            .ok_or("The local shell is unavailable.")?;
        self.agents.controller.local.claim(revision, tab.id)?;
        Ok(Target {
            id: tab.id,
            shell,
            title: tab.title.clone(),
        })
    }

    fn refresh_saved_colors(&self, ui: &AppWindow) {
        let preset = crate::settings::defaults();
        let values = crate::highlight::KINDS
            .iter()
            .filter_map(|kind| preset["highlightColors"][kind].as_str())
            .chain(["#8c929b"]);
        let swatch = |hex: &str| crate::ColorSwatch {
            hex: hex.into(),
            color: crate::colors::parse(hex).unwrap_or_default().color,
        };
        ui.set_settings_color_presets(ModelRc::new(VecModel::from(
            values.map(swatch).collect::<Vec<_>>(),
        )));
        ui.set_settings_saved_colors(ModelRc::new(VecModel::from(
            self.settings.value["savedColors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str())
                .filter(|c| crate::settings::valid_color(c))
                .take(14)
                .map(swatch)
                .collect::<Vec<_>>(),
        )));
    }
    fn agent_snippet(&self, client: &str) -> String {
        let exe = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let json = serde_json::to_string(&exe).unwrap();
        match client {
            "claude"=>format!("claude mcp add --scope user nexssh\n  {json} mcp"),
            "codex"=>format!("[mcp_servers.nexssh]\ncommand = {json}\nargs = [\"mcp\"]"),
            "http"=>serde_json::to_string_pretty(&serde_json::json!({"mcpServers":{"nexssh":{"type":"http","url":self.agents.status.url,"headers":{"Authorization":"Bearer <token>"}}}})).unwrap(),
            _=>serde_json::to_string_pretty(&serde_json::json!({"mcpServers":{"nexssh":{"command":exe,"args":["mcp"]}}})).unwrap(),
        }
    }
    fn refresh_settings(&self, ui: &AppWindow) {
        let update_status = self
            .services
            .updater
            .status(i18n::resolve(self.settings.text("language")));
        let snapshot = self.core.store.snapshot();
        let context = settings_schema::Context {
            fonts: self.services.fonts.as_deref(),
            shells: &self.services.shells,
            editors: &self.services.editors,
            data_dir: &self.core.data_dir,
            servers: &snapshot.servers,
            agents_status: &self.agents.summary,
            update_status: &update_status,
            keychain_status: &self.services.keychain,
        };
        ui.set_settings_rows(settings_schema::rows(
            &self.settings,
            &ui.get_settings_section(),
            &context,
        ));
        let associations = self.settings.value["editorAssociations"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| crate::AssociationRow {
                extensions: v["extensions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
                    .into(),
                editor: v["editor"].as_str().unwrap_or("system").into(),
                command: v["command"].as_str().unwrap_or("").into(),
            })
            .collect::<Vec<_>>();
        ui.set_settings_associations(ModelRc::new(VecModel::from(associations)));
        let lang = i18n::resolve(self.settings.text("language"));
        let mut editors = vec![crate::Choice {
            value: "system".into(),
            label: i18n::tr("settings.editorSystem", lang).into(),
        }];
        editors.extend(self.services.editors.iter().map(|(v, l)| crate::Choice {
            value: v.into(),
            label: l.into(),
        }));
        editors.push(crate::Choice {
            value: "custom".into(),
            label: i18n::tr("settings.editorCustom", lang).into(),
        });
        ui.set_settings_editors(ModelRc::new(VecModel::from(editors)));
        ui.set_settings_data_path(self.core.data_dir.display().to_string().into());
        self.shell_choices(ui);
        ui.set_settings_version(
            i18n::tr("settings.version", lang)
                .replace("{version}", env!("CARGO_PKG_VERSION"))
                .into(),
        );
        ui.set_settings_update_status(update_status.as_str().into());
        ui.set_settings_update_action(self.services.updater.label(lang).into());
        ui.set_settings_update_enabled(self.services.updater.enabled());
        ui.set_update_offer(self.services.updater.offer());
        ui.set_settings_keychain_status(self.services.keychain.as_str().into());
        ui.set_settings_keychain_ok(self.services.keychain_available);
        ui.set_settings_agents_summary(self.agents.summary.as_str().into());
        ui.set_settings_agents_error(self.agents.status.error.is_some());
        ui.set_settings_share_options(ModelRc::new(VecModel::from(
            snapshot
                .servers
                .iter()
                .filter(|s| s.agents == nexssh_core::AgentAccess::Off)
                .map(|s| crate::Choice {
                    value: format!("agent-server:{}", s.id).into(),
                    label: s.name.as_str().into(),
                })
                .collect::<Vec<_>>(),
        )));
        ui.set_settings_agents_enabled(self.settings.boolean("agentsEnabled"));
        ui.set_settings_tunnel_auto_start(self.settings.boolean("tunnelAutoStart"));
        ui.set_settings_snippets(ModelRc::new(VecModel::from(
            ["claude", "codex", "json", "http"]
                .into_iter()
                .map(|client| crate::Choice {
                    value: client.into(),
                    label: self.agent_snippet(client).into(),
                })
                .collect::<Vec<_>>(),
        )));
        self.refresh_saved_colors(ui);
    }

    fn patch_setting(&mut self, ui: &AppWindow, key: &str, value: &str) {
        if key == "localAgentAccess" {
            if !cfg!(windows) || !self.settings.boolean("agentsEnabled") {
                return;
            }
            use nexssh_core::AgentAccess::{Allow, Ask, Off};
            let mode = match value {
                "off" => Off,
                "ask" => Ask,
                "allow" => Allow,
                _ => return,
            };
            // Only Ask/Off are preferences. Full access never survives a tab or app restart.
            if mode != Allow {
                report(ui, self.settings.set(key, value));
            }
            self.agents.controller.local.choose(mode);
            let local = |tab: &&Tab| {
                tab.local_shell.is_some()
                    && matches!(
                        tab.status,
                        SessionStatus::Connecting | SessionStatus::Connected
                    )
            };
            if mode == Allow
                && let Some(tab) = self
                    .active()
                    .filter(local)
                    .or_else(|| self.tabs.iter().rev().find(local))
            {
                let scope = self.agents.controller.local.scope();
                let _ = self.agents.controller.local.claim(scope.revision, tab.id);
            }
            self.refresh_local_agent_access(ui);
            return;
        }

        if let Some(id) = key.strip_prefix("agent-server:") {
            if let Some(mut server) = self.core.store.get(id) {
                server.agents = match value {
                    "ask" => nexssh_core::AgentAccess::Ask,
                    "allow" => nexssh_core::AgentAccess::Allow,
                    _ => nexssh_core::AgentAccess::Off,
                };
                report(ui, self.core.store.save_server(server));
                self.agents.controller.forget_server(id);
                self.core.sessions.revoke_server_sudo(Some(id));
                self.refresh_settings(ui);
            }
            return;
        }
        if let Err(error) = self.settings.set(key, value) {
            ui.set_notice(error.into());
            return;
        }
        if key == "gpuAcceleration" {
            // Renderer selection has no effect on existing terminal models.
            ui.set_gpu_selected(self.settings.boolean(key));
            report(ui, self.settings.flush());
            return;
        }
        self.settings.apply(ui);
        if (key == "tunnelAutoStart" || key == "agentsEnabled") && value == "false" {
            self.tunnel.send(TunnelAction::CancelStartup);
        }
        if key == "agentsEnabled" && value == "false" {
            self.core.sessions.revoke_server_sudo(None);
        }
        if key.starts_with("files") || key == "language" {
            self.refresh_files(ui);
        }
        if matches!(key, "language" | "showAgentCommands") {
            self.refresh_agent_commands(ui);
        }
        if key == "sidebarAutoHide" {
            ui.set_sidebar_hidden(if self.settings.boolean(key) && self.active.is_some() {
                true
            } else {
                self.settings.boolean("sidebarHidden")
            });
        }
        if [
            "language",
            "localShell",
            "editor",
            "highlightKeywords",
            "agentsEnabled",
            "tunnelAutoStart",
        ]
        .contains(&key)
        {
            self.refresh_settings(ui);
        }
        if key == "explorerMenu" {
            let enabled = self.settings.boolean(key);
            self.services.job(move || {
                crate::explorer::apply(enabled)?;
                Ok(None)
            });
        }
        if key == "autoUpdateCheck" && self.settings.boolean(key) {
            self.services.check_updates();
        }
        if key == "agentsEnabled" {
            let _entered = self.runtime.enter();
            self.agents.controller.apply(&self.settings.value);
        }
        for tab in &self.tabs {
            let mut terminal = tab.terminal.lock().unwrap();
            self.configure_highlighting(&mut terminal);
            terminal.dirty = true;
        }
    }

    fn association(
        &mut self,
        ui: &AppWindow,
        index: i32,
        extensions: &str,
        editor: &str,
        command: &str,
    ) {
        let mut rules = self.settings.value["editorAssociations"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let extensions = extensions
            .split([',', ';', ' '])
            .map(|s| s.trim().trim_start_matches("*.").to_lowercase())
            .filter(|s| !s.is_empty())
            .collect::<std::collections::BTreeSet<_>>();
        if index >= 0 && (index as usize) < rules.len() {
            rules.remove(index as usize);
        }
        if !extensions.is_empty() {
            for rule in &mut rules {
                if let Some(list) = rule["extensions"].as_array_mut() {
                    list.retain(|v| !extensions.contains(v.as_str().unwrap_or("")));
                }
            }
            rules.retain(|r| r["extensions"].as_array().is_some_and(|a| !a.is_empty()));
            rules.push(
                serde_json::json!({"extensions":extensions,"editor":editor,"command":command}),
            );
        }
        self.settings.set_value("editorAssociations", rules.into());
        self.refresh_settings(ui);
    }

    fn tunnel_action(&self, ui: &AppWindow, action: TunnelAction) {
        let mut status = ui.get_settings_tunnel();
        if status.phase == "tunnel.working" {
            return;
        }
        status.phase = "tunnel.working".into();
        status.error = "".into();
        ui.set_settings_tunnel(status);
        self.tunnel.send(action);
    }

    fn setting_action(&mut self, ui: &AppWindow, key: &str, value: &str) {
        self.settings.capture(ui);
        match key {
            "renderer-restart" => {
                if self.dialog.is_some()
                    || ui.get_gpu_active() == self.settings.boolean("gpuAcceleration")
                {
                    return;
                }
                let lang = i18n::resolve(self.settings.text("language"));
                if ui.get_file_transfer_active() {
                    ui.set_notice(i18n::tr("renderer.busy", lang).into());
                    return;
                }
                ui.set_prompt_title(i18n::tr("renderer.confirm", lang).into());
                ui.set_prompt_detail(i18n::tr("renderer.warning", lang).into());
                ui.set_prompt_accept_label(i18n::tr("renderer.restart", lang).into());
                ui.set_prompt_fields(ModelRc::default());
                ui.set_prompt_auth(false);
                ui.set_prompt_host_key(false);
                ui.set_prompt_can_accept(true);
                self.dialog = Some(Dialog::RestartRenderer);
                ui.set_prompt_visible(true);
            }
            "tunnel-install" => self.tunnel_action(ui, TunnelAction::Install),
            "tunnel-browse" => self.tunnel_action(ui, TunnelAction::Browse),
            "tunnel-remove" => self.tunnel_action(ui, TunnelAction::Remove),
            "tunnel-stop" => self.tunnel_action(ui, TunnelAction::Stop),
            "tunnel-forget" => self.tunnel_action(ui, TunnelAction::Forget),
            "tunnel-platform" => self
                .services
                .url("https://platform.openai.com/settings/organization/tunnels"),
            "font-smaller" | "font-larger" => {
                let next = (self.settings.number("fontSize")
                    + if key == "font-smaller" { -1.0 } else { 1.0 })
                .clamp(9.0, 28.0);
                self.patch_setting(ui, "fontSize", &next.to_string());
                self.refresh_settings(ui);
            }
            "agents-hide-token" => ui.set_settings_agent_token("".into()),
            "agents-reveal-token" => {
                let agents = Arc::clone(&self.agents.controller);
                let core = Arc::clone(&self.core);
                self.services.job(move || {
                    Ok(Some(ServiceEvent::AgentToken(
                        agents.token_blocking(&core.secrets),
                    )))
                });
            }
            "backup-export" => self.services.export(
                Arc::clone(&self.core),
                self.settings.value.clone(),
                value.into(),
            ),
            "backup-import" => self.services.import(),
            "browse-shell" => self.services.browse("localShellCommand"),
            "browse-editor" => self.services.browse("editorCommand"),
            "copy-data-path" => self.write_clipboard(
                ui,
                &self.core.data_dir.display().to_string(),
                "common.copied",
            ),
            "open-data-path" => self.services.open(self.core.data_dir.clone()),
            "project-home" => self.services.url("https://github.com/likDanil/NexSSH"),
            "logs-show" => {
                if let Some(dir) = crate::logger::dir() {
                    self.services.open(dir)
                }
            }
            "logs-export" => self.services.logs_export(),
            "updates-check" => {
                if self.services.updater.ready() {
                    if self.dialog.is_some() {
                        return;
                    }
                    let lang = i18n::resolve(self.settings.text("language"));
                    ui.set_prompt_title(i18n::tr("update.confirmTitle", lang).into());
                    ui.set_prompt_detail(i18n::tr("update.confirmMessage", lang).into());
                    ui.set_prompt_auth(false);
                    ui.set_prompt_fields(ModelRc::default());
                    ui.set_prompt_host_key(false);
                    ui.set_prompt_can_accept(true);
                    self.dialog = Some(Dialog::InstallUpdate);
                    ui.set_prompt_visible(true);
                } else {
                    self.services.updater.download_or_check();
                }
                self.refresh_settings(ui);
            }
            "agents-clear" => self.agents.controller.clear_activity(),
            "agents-renew" => {
                let lang = i18n::resolve(self.settings.text("language"));
                ui.set_prompt_title(i18n::tr("agents.newTokenTitle", lang).into());
                ui.set_prompt_detail(i18n::tr("agents.newTokenConfirm", lang).into());
                ui.set_prompt_fields(ModelRc::default());
                ui.set_prompt_auth(false);
                ui.set_prompt_host_key(false);
                ui.set_prompt_can_accept(true);
                ui.set_prompt_visible(true);
                self.dialog = Some(Dialog::RenewToken);
            }
            "agents-token" => {
                let agents = Arc::clone(&self.agents.controller);
                let core = Arc::clone(&self.core);
                self.services.job(move || {
                    Ok(Some(ServiceEvent::Clipboard(
                        agents.token_blocking(&core.secrets),
                    )))
                });
            }
            key if key.starts_with("agents-copy-") => {
                let exe = std::env::current_exe()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let json = serde_json::to_string(&exe).unwrap();
                let text=match key {
                    "agents-copy-claude"=>format!("claude mcp add --scope user nexssh {json} mcp"),
                    "agents-copy-codex"=>format!("[mcp_servers.nexssh]\ncommand = {json}\nargs = [\"mcp\"]"),
                    "agents-copy-http"=>serde_json::json!({"mcpServers":{"nexssh":{"type":"http","url":self.agents.status.url,"headers":{"Authorization":"Bearer <token>"}}}}).to_string(),
                    _=>serde_json::json!({"mcpServers":{"nexssh":{"command":exe,"args":["mcp"]}}}).to_string(),
                };
                self.write_clipboard(ui, &text, "agents.copied");
            }
            _ => {}
        }
    }

    fn service_events(&mut self, ui: &AppWindow) {
        if self.services.updater.poll() {
            self.refresh_settings(ui);
        }
        while let Ok(event) = self.services.receiver.try_recv() {
            let lang = i18n::resolve(self.settings.text("language"));
            match event {
                ServiceEvent::AgentToken(token) => {
                    if ui.get_overlay() == "settings" && ui.get_settings_section() == "agents" {
                        ui.set_settings_agent_token(token.into());
                    }
                }
                ServiceEvent::TunnelKey(request, result) => match result {
                    Ok(key) => ui.invoke_show_tunnel_key(
                        request,
                        key.as_ref().map_or("", |value| value.as_str()).into(),
                    ),
                    Err(error) => {
                        ui.invoke_show_tunnel_key(request, "".into());
                        ui.set_notice(error.into());
                    }
                },
                ServiceEvent::Clipboard(text) => self.write_clipboard(ui, &text, "agents.copied"),
                ServiceEvent::Fonts(fonts) => {
                    self.services.fonts = Some(fonts);
                    if ui.get_overlay() == "settings" {
                        self.refresh_settings(ui);
                    }
                }
                ServiceEvent::Metadata {
                    shells,
                    editors,
                    keychain,
                } => {
                    self.services.keychain_available = keychain.is_none();
                    self.services.shells = shells;
                    self.shell_choices(ui);
                    self.services.editors = editors;
                    self.services.keychain = keychain
                        .map(|reason| {
                            i18n::tr("settings.keychainBad", lang).replace("{reason}", &reason)
                        })
                        .unwrap_or_else(|| i18n::tr("settings.keychainOk", lang));
                }
                ServiceEvent::Notice(message) => ui.set_notice(message.into()),
                ServiceEvent::SshConfigImported(summary) => {
                    self.servers(ui);
                    ui.set_notice(
                        i18n::tr("import.sshConfigResult", lang)
                            .replace("{added}", &summary.added.to_string())
                            .replace("{updated}", &summary.updated.to_string())
                            .into(),
                    );
                }
                ServiceEvent::Preference(key, value) => {
                    self.patch_setting(ui, key, &value);
                    self.refresh_settings(ui);
                }
                ServiceEvent::Chosen(backup) => {
                    // A backup replaces the current collection; show exactly what will be replaced first.
                    if self.dialog.is_some() {
                        ui.set_notice("Сначала завершите текущий диалог".into());
                        continue;
                    }
                    let summary = backup.summary();
                    ui.set_prompt_title(i18n::tr("backup.confirmTitle", lang).into());
                    ui.set_prompt_detail(
                        format!(
                            "NexSSH {} · {} серверов · {} групп\n{}\n{} вкладок будут закрыты.",
                            summary.app_version,
                            summary.servers,
                            summary.groups,
                            i18n::tr("backup.confirmReplace", lang),
                            self.tabs.len()
                        )
                        .into(),
                    );
                    ui.set_prompt_fields(ModelRc::new(VecModel::from(if summary.passwords {
                        vec![crate::PromptField {
                            label: i18n::tr("backup.passwordAsk", lang).into(),
                            secret: true,
                            value: "".into(),
                        }]
                    } else {
                        vec![]
                    })));
                    ui.set_prompt_host_key(false);
                    ui.set_prompt_auth(false);
                    ui.set_prompt_can_accept(true);
                    ui.set_prompt_visible(true);
                    self.dialog = Some(Dialog::Restore { backup });
                }
                ServiceEvent::RestorePrepared { backup, passwords } => match passwords {
                    Ok(passwords) => {
                        self.files.cancel();
                        self.files.edits.stop_all();
                        let local = &self.agents.controller.local;
                        if let Some(id) = local.scope().tab {
                            local.close(id);
                        } else {
                            local.reset();
                        }
                        self.core.sessions.close_all();
                        self.tabs.clear();
                        self.active = None;
                        self.tabs_dirty = true;
                        self.services
                            .restore(Arc::clone(&self.core), *backup, passwords);
                    }
                    Err(error) => {
                        ui.set_notice(error.into());
                        ui.set_prompt_fields(ModelRc::new(VecModel::from(vec![
                            crate::PromptField {
                                label: i18n::tr("backup.passwordAsk", lang).into(),
                                secret: true,
                                value: "".into(),
                            },
                        ])));
                        ui.set_prompt_visible(true);
                        self.dialog = Some(Dialog::Restore { backup });
                    }
                },
                ServiceEvent::Restored {
                    settings: value,
                    failed,
                } => {
                    self.settings.replace(value);
                    self.settings.apply(ui);
                    self.collapsed = self.settings.value["collapsedGroups"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect();
                    self.servers(ui);
                    ui.set_notice(
                        if failed == 0 {
                            i18n::tr("backup.restored", lang)
                        } else {
                            format!(
                                "{} · {failed} passwords failed",
                                i18n::tr("backup.restored", lang)
                            )
                        }
                        .into(),
                    );
                    let _entered = self.runtime.enter();
                    self.agents.controller.apply(&self.settings.value);
                }
            }
            if ui.get_overlay() == "settings" {
                self.refresh_settings(ui);
            }
        }
    }

    fn servers(&self, ui: &AppWindow) {
        let filter = self.filter.to_lowercase();
        let snapshot = self.core.store.snapshot();
        let rows: Vec<ServerRow> = snapshot
            .servers
            .into_iter()
            .map(|s| ServerRow {
                signal: self.hub.combine(
                    self.tabs
                        .iter()
                        .filter(|t| t.server_id.as_deref() == Some(&s.id))
                        .map(|t| self.hub.signal(t.id)),
                ),
                id: s.id.clone().into(),
                name: s.name.clone().into(),
                address: s.destination().into(),
                host: s.host.clone().into(),
                group: s.group.clone().into(),
                open_session: self
                    .tabs
                    .iter()
                    .any(|t| t.server_id.as_deref() == Some(&s.id)),
                state: self
                    .tabs
                    .iter()
                    .filter(|t| t.server_id.as_deref() == Some(&s.id))
                    .map(|t| state_code(t.status))
                    .max()
                    .unwrap_or(0),
                auth: match s.auth {
                    nexssh_core::AuthKind::Auto => "Авто",
                    nexssh_core::AuthKind::Password => "Пароль",
                    nexssh_core::AuthKind::Key => "Ключ",
                    nexssh_core::AuthKind::Agent => "SSH-агент",
                }
                .into(),
                ..ServerRow::default()
            })
            .collect();
        let mut groups = snapshot.groups;
        if rows.iter().any(|row| row.group.is_empty()) {
            groups.push(String::new());
        }
        let lang = i18n::resolve(self.settings.text("language"));
        let group_rows = |view: &str, query: &str, size: i32| {
            let folded = self.folded(view);
            let mut list = Vec::new();
            let mut top = 0;
            let mut nav = 0;
            for group in &groups {
                let members: Vec<_> = rows
                    .iter()
                    .filter(|row| row.group == group.as_str() && matches_server(row, query))
                    .collect();
                if members.is_empty() && (!query.is_empty() || view == "quick") {
                    continue;
                }
                let collapsed = query.is_empty() && folded.contains(group);
                if !group.is_empty() || groups.len() > 1 {
                    list.push(ServerRow {
                        signal: self.hub.combine(members.iter().map(|m| m.signal.clone())),
                        header: true,
                        group: group.as_str().into(),
                        name: if group.is_empty() {
                            i18n::tr("navigation.ungrouped", lang).into()
                        } else {
                            group.as_str().into()
                        },
                        top,
                        count: members.len() as i32,
                        collapsed,
                        ..ServerRow::default()
                    });
                    top += 32;
                }
                for server in members {
                    let mut row = server.clone();
                    row.hidden = collapsed && (!group.is_empty() || groups.len() > 1);
                    row.top = top;
                    row.nav = nav;
                    if !row.hidden {
                        top += size;
                        nav += 1;
                    }
                    list.push(row);
                }
            }
            list
        };
        ui.set_grouped_servers(ModelRc::new(VecModel::from(group_rows(
            "side", &filter, 40,
        ))));
        ui.set_home_servers(ModelRc::new(VecModel::from(group_rows("home", "", 38))));
        let quick = group_rows("quick", &ui.get_palette_text().to_lowercase(), 36);
        let visible = quick
            .into_iter()
            .filter(|row| !row.hidden)
            .collect::<Vec<_>>();
        let choices = visible
            .iter()
            .filter(|row| !row.header)
            .cloned()
            .collect::<Vec<_>>();
        ui.set_palette_servers(ModelRc::new(VecModel::from(choices)));
        ui.set_palette_groups(ModelRc::new(VecModel::from(visible)));
        ui.set_servers(ModelRc::new(VecModel::from(rows)));
        ui.set_filter_active(!filter.is_empty());
    }

    fn active(&self) -> Option<&Tab> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    fn open(
        &mut self,
        ui: &AppWindow,
        server: Option<Server>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let selected = self.settings.text("localShell").to_owned();
        self.open_profile(ui, server, &selected)
    }

    fn open_profile(
        &mut self,
        ui: &AppWindow,
        server: Option<Server>,
        selected: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let local = server.is_none();
        let cwd = if server.is_none() {
            self.startup_cwd.take()
        } else {
            None
        };
        let target = if let Some(server) = server {
            Target::Ssh(Box::new(server))
        } else {
            if selected == "custom" {
                Target::Local {
                    command: nexssh_core::LocalCommand::parse(
                        self.settings.text("localShellCommand"),
                        cwd.as_deref(),
                    )?,
                    title: i18n::tr(
                        "settings.shellCustom",
                        i18n::resolve(self.settings.text("language")),
                    ),
                }
            } else {
                let profiles = if self.services.shells.is_empty() {
                    nexssh_core::local::shells()
                } else {
                    self.services.shells.clone()
                };

                let profile = if selected.is_empty() {
                    profiles.first()
                } else {
                    profiles.iter().find(|s| s.id == selected)
                }
                .ok_or("Выбранная оболочка не установлена")?;
                Target::Local {
                    command: profile.command(cwd.as_deref()),
                    title: profile.name.clone(),
                }
            }
        };
        self.start(ui, target);
        if local && let Some(t) = self.tabs.last_mut() {
            t.saved_target["local"]["profile"] = selected.into();
            t.saved_target["local"]["command"] = if selected == "custom" {
                self.settings.text("localShellCommand").into()
            } else {
                serde_json::Value::Null
            };
        }
        Ok(())
    }

    fn start(&mut self, ui: &AppWindow, target: Target) {
        let local_shell = match &target {
            Target::Local { command, .. } => Some(command.clone()),
            Target::Ssh(_) => None,
        };
        let address = target_address(&target);
        let saved_target = match &target {
            Target::Ssh(s) if self.core.store.get(&s.id).is_some() => {
                serde_json::json!({"serverId":s.id})
            }
            Target::Ssh(s) => serde_json::json!({"destination":s.destination()}),
            Target::Local { command, .. } => {
                serde_json::json!({"local":{"cwd":command.cwd.as_ref().map(|p|p.display().to_string()),"profile":self.settings.text("localShell"),"command":if self.settings.text("localShell")=="custom" {Some(self.settings.text("localShellCommand"))}else{None::<&str>}}})
            }
        };
        let (local, server_id) = match &target {
            Target::Ssh(s) => (false, Some(s.id.clone())),
            _ => (true, None),
        };
        let size = size(ui);
        let terminal = Arc::new(Mutex::new(Terminal::with_scrollback(
            size.rows as u16,
            size.cols as u16,
            self.settings.number("scrollback") as usize,
        )));
        let token = self.next_token;
        self.next_token += 1;
        let sink = Arc::new(Sink {
            window: ui.as_weak(),
            token,
            terminal: Arc::clone(&terminal),
            events: self.sender.clone(),
        });
        let _runtime = self.runtime.enter();
        let (id, title) = match target {
            Target::Ssh(server) => {
                let title = server.name.clone();
                (self.core.sessions.open(*server, size, sink), title)
            }
            Target::Local { command, title } => {
                (self.core.sessions.open_local(command, size, sink), title)
            }
        };
        if let Some(server_id) = &server_id {
            self.agents.controller.register_ssh_tab(id, server_id);
        }
        if local {
            let scope = self.agents.controller.local.scope();
            if scope.mode == nexssh_core::AgentAccess::Allow && scope.tab.is_none() {
                let _ = self.agents.controller.local.claim(scope.revision, id);
            }
        }
        self.tabs.push(Tab {
            token,
            id,
            title,
            address,
            local,
            agent_commands_hidden: false,
            local_shell,
            server_id,
            terminal,
            status: SessionStatus::Connecting,
            message: "Подключение…".into(),
            prompts: VecDeque::new(),
            saved_target,
            pending: None,
        });
        if self.hub.background {
            self.tabs_dirty = true;
            return;
        }
        self.select(ui, self.tabs.len() - 1);
        if self.settings.boolean("sidebarAutoHide") {
            ui.set_sidebar_hidden(true);
        }
        ui.set_notice("".into());
    }

    fn select(&mut self, ui: &AppWindow, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        // A paste belongs to its original session. Changing tabs cancels that confirmation.
        self.dialog = None;
        prompts::clear(ui);
        if self.active != Some(index) && ui.get_find_open() {
            if let Some(tab) = self.active() {
                tab.terminal.lock().unwrap().end_find();
            }
            ui.set_find_open(false);
        }
        self.active = Some(index);
        if self.files.session != self.tabs[index].id {
            ui.set_file_entries(ModelRc::default());
            ui.set_file_edits(ModelRc::default());
            ui.set_files_start_folder(false);
            ui.set_files_path("".into());
            ui.set_files_error("".into());
        }
        ui.invoke_close_overlay();
        self.tabs[index].terminal.lock().unwrap().dirty = true;
        self.tabs_dirty = true;
    }

    fn close(&mut self, ui: &AppWindow, index: usize) {
        if let Some(token) = self.tabs.get(index).map(|t| t.token)
            && self.guard_close(ui, Some(token), false, false)
        {
            return;
        }
        self.finish_close(ui, index)
    }
    fn finish_close(&mut self, ui: &AppWindow, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.active == Some(index) {
            ui.set_find_open(false);
        }
        let tab = self.tabs.remove(index);
        for a in &self.agents.status.activity {
            if a.session_id == Some(tab.id) && a.status == crate::agents::ActivityStatus::Running {
                self.agents.controller.cancel_command(a.id);
            }
        }
        for q in &self.agents.status.requests {
            if q.tab == Some(tab.id) {
                self.agents.controller.answer(q.id, false, false);
            }
        }
        self.agents.controller.close_ssh_tab(tab.id);
        self.agents.controller.local.close(tab.id);
        self.files.edits.stop_session(tab.id);
        self.core.sessions.close(tab.id);
        self.dialog = None;
        prompts::clear(ui);
        self.active = if self.tabs.is_empty() || self.active.is_none() {
            None
        } else {
            Some(match self.active.unwrap_or(0) {
                active if active > index => active - 1,
                active => active.min(self.tabs.len() - 1),
            })
        };
        if let Some(tab) = self.active() {
            tab.terminal.lock().unwrap().dirty = true;
        }
        if self.active.is_none() && self.settings.boolean("sidebarAutoHide") {
            ui.set_sidebar_hidden(self.settings.boolean("sidebarHidden"));
        }
        self.tabs_dirty = true;
    }

    fn configure_highlighting(&self, terminal: &mut Terminal) {
        terminal.highlighting = self.settings.boolean("highlightKeywords");
        if terminal.highlighting {
            let colors = &self.settings.value["highlightColors"];
            terminal.highlight_colors = crate::highlight::KINDS.map(|kind| {
                let hex = colors[kind].as_str().unwrap_or("").trim_start_matches('#');
                let rgb = u32::from_str_radix(hex, 16).unwrap_or_default();
                slint::Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
            });
        }
    }

    fn refresh_local_agent_access(&self, ui: &AppWindow) {
        use nexssh_core::AgentAccess::{Allow, Ask, Off};
        let mode = match self.agents.controller.local.scope().mode {
            Off => "off",
            Ask => "ask",
            Allow => "allow",
        };
        if ui.get_local_agent_access() != mode {
            ui.set_local_agent_access(mode.into());
        }
    }

    fn tick(&mut self, ui: &AppWindow) {
        self.server_editor_events(ui);
        self.service_events(ui);
        if let Some(status) = self.tunnel.status() {
            ui.set_settings_tunnel(crate::TunnelStatus {
                source: status.source,
                version: status.version.into(),
                id: status.id.into(),
                phase: status.phase.into(),
                error: status.error.into(),
            });
        }
        let font = crate::fonts::resolve(
            self.services.fonts.as_deref(),
            self.settings.text("fontFamily"),
        );
        if ui.get_resolved_font() != font {
            ui.set_resolved_font(font.into());
        }
        ui.set_render_scale(ui.window().scale_factor());
        let agents_changed = self.agent_events(ui);
        self.file_events(ui);
        self.settings.capture(ui);
        let saved = self.settings.flush_if_due();
        if matches!(saved, Ok(true)) {
            let _entered = self.runtime.enter();
            self.agents.controller.apply(&self.settings.value);
        }
        report(ui, saved);
        // Limit event work per frame so status chatter cannot starve interaction.
        for _ in 0..128 {
            let Ok((token, event)) = self.events.try_recv() else {
                break;
            };
            let Some(tab) = self.tabs.iter_mut().find(|t| t.token == token) else {
                continue;
            };
            match event {
                SessionEvent::Status {
                    status, message, ..
                } => {
                    if status == SessionStatus::Closed {
                        self.agents.controller.close_ssh_tab(tab.id);
                    }
                    if tab.local
                        && matches!(status, SessionStatus::Disconnected | SessionStatus::Closed)
                    {
                        self.agents.controller.local.close(tab.id);
                    }
                    tab.status = status;
                    tab.message = message.unwrap_or_else(|| status_text(status).into());
                    self.tabs_dirty = true;
                }
                SessionEvent::Prompt { id, prompt } => {
                    tab.prompts.push_back((id, prompt));
                    self.hub.dirty = true;
                }
                SessionEvent::PromptClosed { id } => {
                    tab.prompts.retain(|(p, _)| *p != id);
                    if matches!(self.dialog, Some(Dialog::Auth { id: current, .. }) if current == id)
                    {
                        self.dialog = None;
                        prompts::clear(ui);
                    }
                }
                SessionEvent::Log {
                    level: nexssh_core::LogLevel::Error,
                    message,
                } => {
                    tab.message = message;
                    self.tabs_dirty = true;
                }
                _ => {}
            }
        }
        self.refresh_local_agent_access(ui);
        self.activity_tick(ui, agents_changed);
        // Replies such as ConPTY's initial cursor query must also work in background tabs.
        for tab in &self.tabs {
            let replies = tab.terminal.lock().unwrap().replies();
            if !replies.is_empty() {
                let _ = self.core.sessions.write(tab.id, replies);
            }
        }
        if agents_changed || self.tabs_dirty {
            self.refresh_agent_commands(ui);
        }
        let sudo_active = self
            .active()
            .is_some_and(|tab| self.core.sessions.sudo_active(tab.id));
        if ui.get_sudo_active() != sudo_active {
            ui.set_sudo_active(sudo_active);
        }
        if self.tabs_dirty {
            self.metrics
                .retain(|id| self.tabs.iter().any(|t| t.id == id));
            if self.settings.text("restoreTabs") == "always" {
                self.snapshot_tabs(true);
            }
            let rows: Vec<_> = self
                .tabs
                .iter()
                .map(|tab| TabRow {
                    signal: self.hub.signal(tab.id),
                    title: tab.title.clone().into(),
                    status: status_text(tab.status).into(),
                    state: if tab.status == SessionStatus::Disconnected && tab.pending.is_none() {
                        3
                    } else {
                        state_code(tab.status)
                    },
                    local: tab.local,
                })
                .collect();
            ui.set_tabs(ModelRc::new(VecModel::from(rows)));
            ui.set_active_tab(self.active.map_or(-1, |i| i as i32));
            ui.set_active_state(self.active().map_or(0, |t| state_code(t.status)));
            ui.set_active_local(self.active().is_some_and(|t| t.local));
            ui.set_selected_server(
                self.active()
                    .and_then(|t| t.server_id.as_deref())
                    .unwrap_or("")
                    .into(),
            );
            ui.set_status(
                self.active()
                    .map_or("Готово", |t| t.message.as_str())
                    .into(),
            );
            ui.set_status_host(self.active().map_or("", |t| t.address.as_str()).into());
            self.tabs_dirty = false;
            self.servers(ui);
        }
        let metrics_session = self
            .active()
            .filter(|tab| !tab.local && tab.status == SessionStatus::Connected)
            .map(|tab| tab.id);
        let window_size = ui.window().size();
        let window_visible = ui.window().is_visible()
            && !ui.window().is_minimized()
            && window_size.width > 1
            && window_size.height > 1;
        let visible = ui.get_show_status() && window_visible;
        self.metrics.tick(
            &self.core,
            &self.runtime,
            metrics_session.filter(|_| visible),
            std::time::Instant::now(),
        );
        self.metrics.apply(
            ui,
            metrics_session,
            &ui.global::<crate::I18n>().get_language(),
        );
        // Minimized windows can report zero geometry. Retain the PTY/parser's
        // usable size and build frames on reveal. Events and protocol replies
        // above still run while the window is hidden.
        if !window_visible {
            return;
        }
        let Some(tab) = self.active() else {
            terminal::present(ui, Vec::new());
            ui.set_cursor_visible(false);
            ui.set_scrollback(0);
            return;
        };
        let mut terminal = tab.terminal.lock().unwrap();
        terminal.set_theme(ui.get_resolved_theme());
        if terminal.dirty {
            self.configure_highlighting(&mut terminal);
        }
        let size = size(ui);
        if terminal.resize(size.rows as u16, size.cols as u16) {
            let _ = self.core.sessions.resize(tab.id, size);
        }
        if ui.get_find_open() {
            ui.set_find_status(terminal.find_status());
        }
        present_terminal(ui, terminal);
        if self.dialog.is_none()
            && ui.get_hub_page() == ""
            && let Some((id, prompt)) = tab.prompts.front()
            && !matches!(prompt, Prompt::Sudo { .. })
        {
            prompts::show(ui, prompt);
            self.dialog = Some(Dialog::Auth {
                token: tab.token,
                id: *id,
            });
        }
    }

    fn write(&mut self, ui: &AppWindow, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        self.user_input();
        if let Some(tab) = self.active() {
            tab.terminal.lock().unwrap().follow_output();
            report(ui, self.core.sessions.write(tab.id, bytes));
        }
    }

    fn key(&mut self, ui: &AppWindow, text: &str, ctrl: bool, alt: bool, shift: bool) {
        if self.dialog.is_some() {
            return;
        }
        if ctrl && text == "\t" && !self.tabs.is_empty() {
            let step = if shift { self.tabs.len() - 1 } else { 1 };
            self.select(ui, (self.active.unwrap_or(0) + step) % self.tabs.len());
            return;
        }
        if ctrl && shift && text.eq_ignore_ascii_case("w") {
            if let Some(index) = self.active {
                self.close(ui, index);
            }
            return;
        }
        if ctrl && shift && text.eq_ignore_ascii_case("r") {
            self.reconnect_active(ui);
            return;
        }
        if ctrl && shift && text.eq_ignore_ascii_case("b") {
            ui.set_sidebar_hidden(!ui.get_sidebar_hidden());
            return;
        }
        if ctrl && shift && ["`", "~"].contains(&text) {
            report(ui, self.open(ui, None));
            return;
        }
        if ctrl
            && !alt
            && !shift
            && let Ok(index) = text.parse::<usize>()
            && (1..=9).contains(&index)
        {
            self.select(ui, index - 1);
            return;
        }
        if text == char::from(slint::platform::Key::F11).to_string() {
            ui.window().set_fullscreen(!ui.window().is_fullscreen());
            return;
        }
        if ctrl && !alt && ["=", "+", "-", "0"].contains(&text) {
            ui.set_font_size(if text == "0" {
                13.0
            } else {
                (ui.get_font_size() + if text == "-" { -1.0 } else { 1.0 }).clamp(9.0, 28.0)
            });
            return;
        }
        if text == "\n"
            && self
                .active()
                .is_some_and(|t| t.status == SessionStatus::Disconnected)
        {
            self.reconnect_active(ui);
            return;
        }
        if ctrl && shift && text.eq_ignore_ascii_case("v") {
            self.paste(ui);
            return;
        }
        if ctrl && shift && text.eq_ignore_ascii_case("c") {
            self.copy(ui);
            return;
        }
        if shift && text == char::from(slint::platform::Key::PageUp).to_string() {
            self.scroll(15);
            return;
        }
        if shift && text == char::from(slint::platform::Key::PageDown).to_string() {
            self.scroll(-15);
            return;
        }
        let application = self.active().is_some_and(|t| {
            t.terminal
                .lock()
                .unwrap()
                .parser
                .screen()
                .application_cursor()
        });
        self.write(
            ui,
            terminal::encode_key(text, ctrl, alt, shift, application),
        );
    }

    fn scroll(&self, lines: i32) {
        if let Some(tab) = self.active() {
            tab.terminal.lock().unwrap().scroll(lines);
        }
    }

    fn write_clipboard(&self, ui: &AppWindow, text: &str, message_key: &str) {
        if text.is_empty() {
            return;
        }
        match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text)) {
            Ok(()) => {
                let message = i18n::tr(message_key, i18n::resolve(self.settings.text("language")))
                    .replace("{text}", text);
                ui.invoke_show_copy_notice(message.into());
            }
            Err(error) => ui.set_notice(error.to_string().into()),
        }
    }

    fn copy(&self, ui: &AppWindow) {
        let Some(tab) = self.active() else { return };
        let terminal = tab.terminal.lock().unwrap();
        let selected = terminal.selected();
        let contents = if selected.is_empty() {
            terminal.parser.screen().contents()
        } else {
            selected
        };
        drop(terminal);
        self.write_clipboard(ui, &contents, "agents.copied");
    }

    fn paste(&mut self, ui: &AppWindow) {
        if self.dialog.is_some() {
            return;
        }
        let Some(tab) = self.active() else { return };
        let text = match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
            Ok(text) => text,
            Err(error) => {
                ui.set_notice(error.to_string().into());
                return;
            }
        };
        if text.len() > 1024 * 1024 {
            ui.set_notice("Слишком большой текст для вставки (больше 1 МиБ)".into());
            return;
        }
        let bracketed = tab
            .terminal
            .lock()
            .unwrap()
            .parser
            .screen()
            .bracketed_paste();
        if text.contains(['\n', '\r'])
            && (self.settings.text("pasteWarning") == "always"
                || (self.settings.text("pasteWarning") == "auto" && !bracketed))
        {
            ui.set_prompt_title("Вставить несколько строк?".into());
            ui.set_prompt_detail(
                format!(
                    "Текст может выполнить команды в терминале.\n\n{}",
                    text.chars().take(800).collect::<String>()
                )
                .into(),
            );
            ui.set_prompt_fields(ModelRc::default());
            ui.set_prompt_host_key(false);
            ui.set_prompt_can_accept(true);
            ui.set_prompt_visible(true);
            self.dialog = Some(Dialog::Paste {
                session: tab.id,
                text,
            });
        } else {
            let bytes = tab.terminal.lock().unwrap().paste(&text);
            self.write(ui, bytes);
        }
    }

    fn answer(&mut self, ui: &AppWindow, accept: bool) {
        match self.dialog.take() {
            Some(Dialog::Auth { token, id }) => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.token == token)
                    && let Some(index) = tab.prompts.iter().position(|(p, _)| *p == id)
                {
                    let (_, prompt) = tab.prompts.remove(index).unwrap();
                    report(
                        ui,
                        self.core
                            .sessions
                            .answer(id, prompts::reply(ui, &prompt, accept)),
                    );
                }
            }
            Some(Dialog::Paste { session, text }) if accept => {
                if let Some(tab) = self.tabs.iter().find(|t| t.id == session) {
                    let mut terminal = tab.terminal.lock().unwrap();
                    let bytes = terminal.paste(&text);
                    terminal.follow_output();
                    report(ui, self.core.sessions.write(session, bytes));
                }
            }
            Some(Dialog::Restore { backup }) if accept => {
                let password = ui
                    .get_prompt_fields()
                    .row_data(0)
                    .map(|f| f.value.to_string())
                    .unwrap_or_default();
                self.services.prepare_restore(backup, password);
            }
            Some(Dialog::Agent { id }) => {
                self.agents
                    .controller
                    .answer(id, accept, accept && ui.get_remember_agent());
            }
            Some(Dialog::RenewToken) if accept => {
                self.core.sessions.revoke_server_sudo(None);
                self.tunnel.send(TunnelAction::Stop);
                let agents = Arc::clone(&self.agents.controller);
                let core = Arc::clone(&self.core);
                self.services.job(move || {
                    agents.renew_token_blocking(&core.secrets);
                    Ok(Some(ServiceEvent::Notice("Token updated".into())))
                });
            }
            Some(Dialog::RestoreTabs) if accept => self.restore_tabs(ui),
            Some(Dialog::RestartRenderer) if accept => {
                if ui.get_file_transfer_active() {
                    let lang = i18n::resolve(self.settings.text("language"));
                    ui.set_notice(i18n::tr("renderer.busy", lang).into());
                } else if ui.get_gpu_active() != self.settings.boolean("gpuAcceleration") {
                    self.settings.capture_window(ui);
                    self.settings.capture(ui);
                    self.snapshot_tabs(self.settings.text("restoreTabs") != "never");
                    match self.settings.flush() {
                        Err(error) => ui.set_notice(error.to_string().into()),
                        Ok(_) => match slint::quit_event_loop() {
                            Ok(()) => self.restart_requested = true,
                            Err(error) => ui.set_notice(error.to_string().into()),
                        },
                    }
                }
            }
            Some(Dialog::InstallUpdate) if accept => {
                self.settings.capture_window(ui);
                self.snapshot_tabs(true);
                if let Err(error) = self
                    .settings
                    .flush()
                    .map_err(|e| e.to_string())
                    .and_then(|_| self.services.updater.install().map_err(|e| e.to_string()))
                {
                    ui.set_notice(error.into());
                } else {
                    let _ = slint::quit_event_loop();
                }
            }
            Some(Dialog::DeleteServer { id, name }) if accept => {
                if ui.get_overlay() == "server" && ui.get_server_form().id == id {
                    self.server_editor.cancel(ui);
                    ui.invoke_close_overlay();
                }
                self.server_editor.delete(Arc::clone(&self.core), id, name);
            }
            Some(Dialog::File {
                session,
                action,
                path,
            }) if accept => {
                let value = ui
                    .get_prompt_fields()
                    .row_data(0)
                    .map(|f| f.value.trim().to_owned())
                    .unwrap_or_default();
                if !crate::files::valid_value(&action, &value) {
                    let ru = ui.global::<crate::I18n>().get_language() == "ru";
                    ui.set_prompt_detail(
                        if action == "chmod" {
                            if ru {
                                "Введите права от 000 до 7777 (восьмеричные цифры)."
                            } else {
                                "Enter 3 or 4 octal permission digits."
                            }
                        } else if ru {
                            "Введите имя без разделителей пути."
                        } else {
                            "Enter a name without path separators."
                        }
                        .into(),
                    );
                    self.dialog = Some(Dialog::File {
                        session,
                        action,
                        path,
                    });
                    return;
                }
                self.files.change(
                    Arc::clone(&self.core),
                    &self.runtime,
                    session,
                    action,
                    path,
                    value,
                );
            }
            Some(Dialog::StopEdit { id }) if accept => self.files.edits.stop(id),
            _ => {}
        }
        prompts::clear(ui);
        ui.invoke_focus_terminal();
    }
}

fn matches_server(row: &ServerRow, filter: &str) -> bool {
    format!("{} {} {}", row.name, row.address, row.group)
        .to_lowercase()
        .contains(filter)
}

fn status_text(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Connecting => "Подключение…",
        SessionStatus::Connected => "Подключено",
        SessionStatus::Disconnected => "Соединение завершено",
        SessionStatus::Closed => "Закрыто",
    }
}

fn state_code(status: SessionStatus) -> i32 {
    match status {
        SessionStatus::Connecting => 1,
        SessionStatus::Connected => 2,
        _ => 0,
    }
}

fn size(ui: &AppWindow) -> PtySize {
    PtySize::new(
        ui.get_terminal_cols().clamp(2, 400) as u32,
        ui.get_terminal_rows().clamp(2, 150) as u32,
    )
}

fn report<T, E: std::fmt::Display>(ui: &AppWindow, result: Result<T, E>) {
    if let Err(error) = result {
        ui.set_notice(error.to_string().into());
    }
}

fn target_address(target: &Target) -> String {
    match target {
        Target::Local { title, .. } => title.clone(),
        Target::Ssh(server) => {
            let host = if server.host.contains(':') {
                format!("[{}]", server.host)
            } else {
                server.host.clone()
            };
            let user = if server.user.is_empty() {
                String::new()
            } else {
                format!("{}@", server.user)
            };
            format!(
                "{user}{host}{}",
                if server.port == 22 {
                    String::new()
                } else {
                    format!(":{}", server.port)
                }
            )
        }
    }
}

fn show_window(ui: &AppWindow) -> Result<(), slint::PlatformError> {
    use slint::winit_030::WinitWindowAccessor;
    ui.show()?;
    ui.window().set_minimized(false);
    ui.window()
        .with_winit_window(|window| window.focus_window());
    Ok(())
}

fn open_launch_folders(app: &mut App, ui: &AppWindow, launch: crate::instance::Launch) {
    for folder in launch.folders {
        app.startup_cwd = Some(folder);
        report(ui, app.open(ui, None));
    }
}

fn bind_agent_selection(ui: &AppWindow) {
    use slint::winit_030::{
        EventResult, WinitWindowAccessor,
        winit::event::{ElementState, MouseButton, WindowEvent},
    };

    // Observe the left button without putting a TouchArea over the selectable TextInput.
    let weak = ui.as_weak();
    let mut selecting_tab = None;
    ui.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: button,
                ..
            } => {
                if let Some(ui) = weak.upgrade() {
                    if *button == ElementState::Pressed {
                        selecting_tab = Some(ui.get_active_tab());
                        ui.invoke_finish_agent_selection(false);
                    } else if selecting_tab.take() == Some(ui.get_active_tab()) {
                        ui.invoke_finish_agent_selection(true);
                    }
                }
            }
            WindowEvent::Focused(false) => selecting_tab = None,
            _ => {}
        }
        EventResult::Propagate
    });
}

fn bind_terminal_search(ui: &AppWindow, app: &Rc<RefCell<App>>) {
    let weak = ui.as_weak();
    let state = Rc::clone(app);
    ui.on_terminal_find(move |query, case, word, regex, direction| {
        if let Some(window) = weak.upgrade()
            && let Some(tab) = state.borrow().active()
        {
            let mut terminal = tab.terminal.lock().unwrap();
            terminal.find(&query, case, word, regex, direction);
            window.set_find_status(terminal.find_status());
        }
    });
    let state = Rc::clone(app);
    ui.on_terminal_find_seed(move || {
        state
            .borrow()
            .active()
            .map_or_else(Default::default, |tab| {
                let selected = tab.terminal.lock().unwrap().selected();
                if selected.contains(['\n', '\r']) {
                    Default::default()
                } else {
                    selected.into()
                }
            })
    });
    let state = Rc::clone(app);
    let weak = ui.as_weak();
    ui.on_terminal_find_close(move || {
        if let Some(tab) = state.borrow().active() {
            tab.terminal.lock().unwrap().end_find();
        }
        if let Some(window) = weak.upgrade() {
            window.set_find_status(Default::default());
        }
    });
}

pub fn run(
    data_dir: std::path::PathBuf,
    mut primary: crate::instance::Primary,
    launch: crate::instance::Launch,
) -> Result<bool, Box<dyn std::error::Error>> {
    crate::logger::init();
    let settings = Settings::load(&data_dir)?;
    let gpu_active = match std::env::var("SLINT_BACKEND").as_deref() {
        Ok("winit-skia-software" | "winit-software" | "headless") => false,
        Ok("winit-skia" | "winit-skia-wgpu" | "winit-skia-opengl" | "winit-femtovg") => true,
        _ => settings.boolean("gpuAcceleration"),
    };
    #[cfg(windows)]
    let (drop_sender, local_drops) = mpsc::channel();
    let before_redraw = Rc::new(std::cell::OnceCell::new());
    // The inspector installs its own headless backend when the first window is made.
    if std::env::var("SLINT_BACKEND").as_deref() != Ok("headless") {
        let mut shortcuts = crate::keyboard::Shortcuts::default();
        shortcuts.before_redraw = before_redraw.clone();
        #[cfg(windows)]
        let shortcuts = {
            let mut shortcuts = shortcuts;
            shortcuts.file_drops = Some(drop_sender);
            shortcuts
        };
        let mut backend =
            slint::BackendSelector::new().with_winit_custom_application_handler(shortcuts);
        #[cfg(windows)]
        {
            backend = backend.with_winit_window_attributes_hook(|attributes| {
                use slint::winit_030::winit::platform::windows::{
                    CornerPreference, WindowAttributesExtWindows,
                };
                // DWM rounds restored windows; maximized/full-screen corners stay square.
                attributes
                    .with_undecorated_shadow(true)
                    .with_corner_preference(CornerPreference::Round)
            });
        }
        if std::env::var_os("SLINT_BACKEND").is_none() {
            backend = backend.backend_name("winit".into());
            let renderer = if gpu_active { "skia" } else { "skia-software" };
            backend = backend.renderer_name(renderer.into());
        }
        backend.select()?;
    }
    let ui = AppWindow::new()?;
    ui.set_version_number(env!("CARGO_PKG_VERSION").into());
    ui.set_gpu_active(gpu_active);
    ui.set_find_command_shift(!cfg!(target_os = "macos"));
    ui.set_file_drag_out_enabled(cfg!(windows));
    ui.set_local_agent_supported(cfg!(windows));
    i18n::init(&ui, settings.text("language"));
    crate::colors::init(&ui);
    settings.apply(&ui);
    if let Some(path) = &settings.recovery {
        ui.set_notice(format!("Повреждённые настройки сохранены: {path}").into());
    }
    let collapsed = settings.value["collapsedGroups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect();
    let core = Arc::new(Core::open(data_dir)?);
    let services = services::Services::new(Arc::clone(&core));
    let (sender, events) = mpsc::channel();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let agents = crate::agents_ui::AgentUi::new(Arc::clone(&core), &runtime, &settings.value);
    let app = Rc::new(RefCell::new(App {
        hub: activity::Hub::load(&settings),
        startup_cwd: None,
        tunnel: secure_tunnel::Tunnel::new(
            Arc::clone(&core),
            Arc::clone(&agents.controller),
            settings.boolean("tunnelAutoStart") && settings.boolean("agentsEnabled"),
        ),
        files: crate::files::Files::new(&core),
        metrics: crate::metrics::Monitor::default(),
        core,
        settings,
        services,
        agents,
        runtime,
        sender,
        events,
        tabs: vec![],
        active: None,
        next_token: 1,
        filter: String::new(),
        collapsed,
        dialog: None,
        tabs_dirty: true,
        restart_requested: false,
        server_editor: crate::server_editor::Editor::default(),
    }));
    app.borrow().servers(&ui);
    {
        let mut state = app.borrow_mut();
        open_launch_folders(&mut state, &ui, launch);
        let enabled = state.settings.boolean("explorerMenu");
        state.services.job(move || {
            crate::explorer::apply(enabled)?;
            Ok(None)
        });
    }

    if app.borrow().settings.boolean("autoUpdateCheck") {
        app.borrow_mut().services.check_updates();
    }
    // Each callback owns a weak UI handle so closing the window releases its component tree.
    // Present once per native redraw. The service timer remains a fallback
    // for headless windows, PTY resize, control events and protocol replies.
    let weak_app = Rc::downgrade(&app);
    let weak_ui = ui.as_weak();
    let _ = before_redraw.set(Box::new(move || {
        if let (Some(app), Some(ui)) = (weak_app.upgrade(), weak_ui.upgrade())
            && let Ok(state) = app.try_borrow()
            && let Some(tab) = state.active()
            && let Ok(terminal) = tab.terminal.try_lock()
            && terminal.dirty
            && ui.window().is_visible()
            && !ui.window().is_minimized()
        {
            present_terminal(&ui, terminal);
        }
    }));
    macro_rules! bind {
        ($callback:ident, |$state:ident, $window:ident $(, $arg:ident)*| $body:block) => {{
            let state = Rc::clone(&app);
            let weak = ui.as_weak();
            ui.$callback(move |$($arg),*| {
                if let Some($window) = weak.upgrade() {
                    let $state = &mut *state.borrow_mut();
                    $body
                }
            });
        }};
    }
    bind_agent_selection(&ui);
    bind!(on_hub, |state, window, op, id| {
        state.hub_action(&window, &op, &id);
    });
    bind_terminal_search(&ui, &app);
    bind!(on_file_action, |state, window, key, path| {
        state.file_action(&window, &key, &path);
    });
    bind!(on_files_show_hidden, |state, window, show| {
        state.patch_setting(
            &window,
            "filesShowHidden",
            if show { "true" } else { "false" },
        );
    });
    bind!(on_settings_save_color, |state, window, color, save| {
        let mut saved = state.settings.value["savedColors"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        saved.retain(|c| c.as_str() != Some(color.as_str()));
        if save && crate::settings::valid_color(&color) {
            if saved.len() >= 14 {
                saved.remove(0);
            }
            saved.push(color.to_string().into());
        }
        state.settings.set_value("savedColors", saved.into());
        state.refresh_saved_colors(&window);
    });
    bind!(on_open_settings, |state, window| {
        state.refresh_settings(&window);
        window.set_overlay("settings".into());
    });
    bind!(on_settings_select, |state, window, section| {
        if settings_schema::SECTIONS.contains(&section.as_str()) {
            window.set_settings_section(section);
            state.refresh_settings(&window);
        }
    });
    bind!(on_open_releases, |state, _window| {
        state
            .services
            .url("https://github.com/likDanil/NexSSH/releases");
    });
    bind!(on_settings_update, |state, window, key, value| {
        state.patch_setting(&window, &key, &value);
    });
    bind!(on_settings_action, |state, window, key, value| {
        state.setting_action(&window, &key, &value);
    });
    bind!(on_tunnel_connect, |state, window, id, key| {
        state.tunnel_action(
            &window,
            TunnelAction::Link(id.to_string(), zeroize::Zeroizing::new(key.to_string())),
        );
    });
    bind!(on_tunnel_reveal_key, |state, _window, request, id| {
        let core = Arc::clone(&state.core);
        state.services.job(move || {
            Ok(Some(ServiceEvent::TunnelKey(
                request,
                secure_tunnel::saved_key(&core, &id).map_err(|error| error.to_string()),
            )))
        });
    });
    bind!(
        on_settings_association,
        |state, window, index, extensions, editor, command| {
            state.association(&window, index, &extensions, &editor, &command);
        }
    );
    bind!(on_open_local, |state, window| {
        report(&window, state.open(&window, None));
    });
    bind!(on_connect_server, |state, window, id| {
        if let Some(server) = state.core.store.get(&id) {
            state.connect_server(&window, server, false);
        }
    });
    bind!(on_quick_connect, |state, window, destination| {
        if let Some(server) = state.core.store.find(&destination) {
            report(&window, state.open(&window, Some(server)));
            return;
        }
        match Destination::parse(&destination) {
            Ok(d) => report(&window, state.open(&window, Some(d.to_server()))),
            Err(error) => window.set_notice(error.to_string().into()),
        }
    });
    ui.on_row_at(navigation::row_at);
    bind!(on_filter_servers, |state, window, filter| {
        state.filter = filter.to_string();
        state.servers(&window);
    });
    bind!(on_palette_query, |state, window, _query| {
        state.servers(&window);
    });
    bind!(on_group_command, |state,
                             window,
                             view,
                             action,
                             group,
                             name| {
        state.group_command(&window, &view, &action, &group, &name);
    });
    bind!(on_move_row, |state, window, view, source, target, after| {
        state.move_row(&window, &view, source, target, after);
    });
    bind!(on_choose_shell, |state, window, profile| {
        if profile == "settings" {
            window.set_settings_section("terminal".into());
            state.refresh_settings(&window);
            window.set_overlay("settings".into());
        } else {
            report(&window, state.open_profile(&window, None, &profile));
        }
    });
    bind!(on_refresh_servers, |state, window| {
        state.servers(&window);
    });
    bind!(on_toggle_group, |state, window, group| {
        if !state.collapsed.remove(group.as_str()) {
            state.collapsed.insert(group.to_string());
        }
        state
            .settings
            .set_value("collapsedGroups", serde_json::json!(state.collapsed));
        state.servers(&window);
    });
    bind!(on_show_home, |state, window| {
        state.active = None;
        if state.settings.boolean("sidebarAutoHide") {
            window.set_sidebar_hidden(state.settings.boolean("sidebarHidden"));
        }
        state.tabs_dirty = true;
        state.dialog = None;
        prompts::clear(&window);
        window.invoke_close_overlay();
    });
    bind!(on_save_server, |state, window, connect| {
        state.server_editor.save(
            &window,
            Arc::clone(&state.core),
            connect,
            i18n::resolve(state.settings.text("language")),
        );
    });
    bind!(on_server_action, |state, window, action, id| {
        state.server_action(&window, &action, &id);
    });
    bind!(on_import_servers, |state, window| {
        use slint::winit_030::WinitWindowAccessor;

        let lang = i18n::resolve(state.settings.text("language"));
        let picker = window
            .window()
            .with_winit_window(|owner| rfd::FileDialog::new().set_parent(owner))
            .unwrap_or_default()
            .set_title(i18n::tr("import.sshConfigChooseFile", lang));
        state
            .services
            .import_ssh_config(Arc::clone(&state.core), picker);
    });
    bind!(on_dismiss_notice, |_state, window| {
        window.set_notice("".into());
    });
    bind!(on_close_window, |state, window| {
        state.request_close(&window);
    });
    bind!(on_close_decide, |state,
                            window,
                            action,
                            remember,
                            reopen| {
        state.decide_close(&window, &action, remember, reopen);
    });
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_close_window();
        }
        slint::CloseRequestResponse::KeepWindowShown
    });
    bind!(on_reorder_tabs, |state, _window, from, slot| {
        state.reorder_tabs(from as usize, slot as usize);
    });
    bind!(on_duplicate_tab, |state, window, index| {
        state.duplicate_tab(&window, index as usize);
    });
    bind!(on_select_tab, |state, window, index| {
        state.select(&window, index as usize);
    });
    bind!(on_close_tab, |state, window, index| {
        state.close(&window, index as usize);
    });
    bind!(on_set_agent_commands_hidden, |state, window, hidden| {
        state.set_agent_commands_hidden(&window, hidden);
    });
    bind!(on_reconnect, |state, window| {
        state.reconnect_active(&window);
    });
    bind!(on_terminal_key, |state, window, text, ctrl, alt, shift| {
        state.key(&window, &text, ctrl, alt, shift);
    });
    bind!(on_scroll_terminal, |state, window, lines| {
        state.scroll(lines);
        window.window().request_redraw();
    });
    bind!(on_scroll_selection, |state, _window, lines, row, col| {
        if let Some(tab) = state.active() {
            tab.terminal
                .lock()
                .unwrap()
                .scroll_selection(lines, row, col);
        }
    });
    bind!(on_copy_screen, |state, window| {
        state.copy(&window);
    });
    bind!(on_paste, |state, window| {
        state.paste(&window);
    });
    bind!(on_terminal_select, |state, window, row, col, phase| {
        if let Some(tab) = state.active() {
            tab.terminal.lock().unwrap().select(row, col, phase == 0);
        }
        if phase == 2
            && state.settings.boolean("copyOnSelect")
            && state
                .active()
                .is_some_and(|t| !t.terminal.lock().unwrap().selected().is_empty())
        {
            state.copy(&window);
        }
    });
    {
        let weak = ui.as_weak();
        ui.on_terminal_link_at(move |row, col| {
            weak.upgrade()
                .map_or_else(Default::default, |ui| terminal::link_at(&ui, row, col))
        });
    }
    bind!(on_terminal_open_link, |state, _window, link| {
        state.services.open_terminal_link(link.as_str());
    });
    bind!(on_terminal_context, |state, window, x, y| {
        if state.settings.boolean("rightClickPaste") {
            if state
                .active()
                .is_some_and(|t| !t.terminal.lock().unwrap().selected().is_empty())
            {
                state.copy(&window);
            } else {
                state.paste(&window);
            }
        } else {
            window.invoke_show_terminal_menu(x, y);
        }
    });
    bind!(on_answer_prompt, |state, window, accept| {
        state.answer(&window, accept);
    });
    bind!(on_revoke_sudo, |state, window| {
        if let Some(tab) = state.active() {
            state.core.sessions.revoke_sudo(tab.id);
            window.set_sudo_active(false);
        }
    });

    let tray = if std::env::var("SLINT_BACKEND").is_ok_and(|s| s == "headless") {
        None
    } else {
        crate::Tray::new().ok()
    };
    if let Some(tray) = &tray {
        ui.set_tray_available(true);
        let weak = ui.as_weak();
        tray.on_open(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, show_window(&ui));
            }
        });
        let state = Rc::clone(&app);
        let weak = ui.as_weak();
        tray.on_quit(move || {
            if let Some(ui) = weak.upgrade() {
                let mut state = state.borrow_mut();
                let reopen = state.settings.text("restoreTabs") == "always";
                state.decide_close(&ui, "quit", false, reopen);
            }
        });
        let lang = i18n::resolve(app.borrow().settings.text("language"));
        tray.set_open_label(i18n::tr("tray.open", lang).into());
        tray.set_quit_label(i18n::tr("close.quit", lang).into());
    }
    {
        let mut app = app.borrow_mut();
        if app.settings.value["lastTabs"]["tabs"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
        {
            match app.settings.text("restoreTabs") {
                "always" => app.restore_tabs(&ui),
                "ask" => {
                    let lang = i18n::resolve(app.settings.text("language"));
                    ui.set_prompt_title(i18n::tr("settings.restoreTabs", lang).into());
                    ui.set_prompt_detail(
                        app.settings.value["lastTabs"]["tabs"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter_map(|t| t["title"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                            .into(),
                    );
                    ui.set_prompt_fields(ModelRc::default());
                    ui.set_prompt_auth(false);
                    ui.set_prompt_host_key(false);
                    ui.set_prompt_can_accept(true);
                    ui.set_prompt_visible(true);
                    app.dialog = Some(Dialog::RestoreTabs);
                }
                _ => {}
            }
        }
    }
    let timer = Rc::new(Timer::default());
    let cadence = Rc::downgrade(&timer);
    let launches = primary.take_requests();
    let weak = ui.as_weak();
    let tick_app = Rc::clone(&app);
    timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        if let Some(ui) = weak.upgrade() {
            let mut app = tick_app.borrow_mut();
            for launch in launches.try_iter().take(32) {
                report(&ui, show_window(&ui));
                open_launch_folders(&mut app, &ui, launch);
            }
            app.tick(&ui);
            // Terminal output wakes the renderer directly. Slow service polling
            // only when there are no live tabs and no transfer to service.
            let delay = if !app.tabs.is_empty() || ui.get_file_transfer_active() {
                16
            } else if ui.window().is_minimized() || !ui.window().is_visible() {
                150
            } else {
                50
            };
            let interval = Duration::from_millis(delay);
            if let Some(timer) = cadence.upgrade()
                && timer.interval() != interval
            {
                timer.set_interval(interval);
            }
            #[cfg(windows)]
            app.drop_local_files(&ui, &local_drops);
        }
    });
    let shown = app.borrow().settings.show_with_placement(&ui);
    let placement_timer = Timer::default();
    let placement_app = Rc::clone(&app);
    let weak = ui.as_weak();
    placement_timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
        if let Some(ui) = weak.upgrade() {
            placement_app.borrow_mut().settings.capture_window(&ui);
        }
    });
    let result = shown.and_then(|_| slint::run_event_loop());
    placement_timer.stop();
    timer.stop();
    primary.stop_accepting();
    let mut app = app.borrow_mut();
    app.settings.capture_window(&ui);
    let result = result.and_then(|_| ui.hide());
    app.tunnel.shutdown();
    app.metrics.stop();
    app.files.cancel();
    app.files.edits.stop_all();
    app.agents
        .controller
        .apply(&serde_json::json!({"agentsEnabled":false}));
    app.core.sessions.close_all();
    // Let the core release local child processes and connections before dropping its runtime.
    app.runtime.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            while app.core.sessions.session_count() > 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
    });
    app.settings.capture(&ui);
    app.settings.flush()?;
    result?;
    Ok(app.restart_requested)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(debug_assertions)]
    use i_slint_backend_testing::ElementHandle;
    use slint::Model;
    #[cfg(debug_assertions)]
    use slint::platform::{PointerEventButton, WindowEvent};
    use std::time::Instant;

    #[test]
    #[cfg(debug_assertions)]
    fn terminal_context_menu_follows_the_right_click_and_flips_at_edges() {
        let (ui, _app, _dir) = setup();
        ui.set_tabs(ModelRc::new(VecModel::from(vec![TabRow::default()])));
        ui.set_active_tab(0);
        ui.set_active_state(2);
        let weak = ui.as_weak();
        ui.on_terminal_context(move |x, y| weak.unwrap().invoke_show_terminal_menu(x, y));
        let window = ui.window();
        let click = |x, y| {
            let position = slint::LogicalPosition::new(x, y);
            let button = PointerEventButton::Right;
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
        };
        let panel = || {
            ElementHandle::find_by_element_id(&ui, "AppWindow::menu-panel")
                .next()
                .unwrap()
        };

        click(420.0, 175.0);
        assert_eq!(
            panel().absolute_position(),
            slint::LogicalPosition::new(420.0, 175.0)
        );
        ui.invoke_close_overlay();

        click(1120.0, 670.0);
        let menu = panel();
        let position = menu.absolute_position();
        let size = menu.size();
        assert_eq!(position.x + size.width, 1120.0);
        assert_eq!(position.y + size.height, 670.0);
        ui.invoke_close_overlay();

        ui.set_overlay("menu".into());
        assert_eq!(
            panel().absolute_position(),
            slint::LogicalPosition::new(800.0, 40.0)
        );
    }

    #[test]
    #[cfg(debug_assertions)]
    fn terminal_drag_scrolls_at_either_edge_until_release() {
        let (ui, _app, _dir) = setup();
        ui.set_tabs(ModelRc::new(VecModel::from(vec![TabRow::default()])));
        ui.set_active_tab(0);
        ui.set_active_state(2);
        let area = ElementHandle::find_by_element_id(&ui, "AppWindow::terminal-pointer")
            .next()
            .unwrap();
        let origin = area.absolute_position();
        let height = area.size().height;
        let events = Rc::new(RefCell::new(Vec::new()));
        let received = Rc::clone(&events);
        ui.on_scroll_selection(move |lines, row, _| received.borrow_mut().push((lines, row)));
        let window = ui.window();
        let button = PointerEventButton::Left;
        let start = slint::LogicalPosition::new(origin.x + 30.0, origin.y + height / 2.0);
        let top = slint::LogicalPosition::new(start.x, origin.y + 2.0);
        let bottom = slint::LogicalPosition::new(start.x, origin.y + height - 2.0);
        let advance = || i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));

        window.dispatch_event(WindowEvent::PointerPressed {
            position: start,
            button,
        });
        window.dispatch_event(WindowEvent::PointerMoved { position: top });
        advance();
        window.dispatch_event(WindowEvent::PointerMoved { position: bottom });
        advance();
        window.dispatch_event(WindowEvent::PointerReleased {
            position: bottom,
            button,
        });
        advance();
        assert_eq!(
            &*events.borrow(),
            &[(1, 0), (-1, ui.get_terminal_rows() - 1)]
        );
    }

    #[test]
    #[cfg(debug_assertions)]
    fn agent_confirmation_remembers_only_an_accepted_agent_and_server_pair() {
        use std::{
            future::Future,
            pin::Pin,
            task::{Context, Poll, Waker},
        };

        fn poll_confirmation(
            runtime: &tokio::runtime::Runtime,
            request: Pin<&mut impl Future<Output = Result<(), String>>>,
        ) -> Poll<Result<(), String>> {
            let _runtime = runtime.enter();
            request.poll(&mut Context::from_waker(Waker::noop()))
        }

        let (ui, mut app, _dir) = setup();
        let controller = Arc::clone(&app.agents.controller);
        let server = Server {
            id: "server".into(),
            name: "Test server".into(),
            agents: nexssh_core::AgentAccess::Ask,
            ..Default::default()
        };

        let mut first = Box::pin(controller.test_confirmation("Agent A", &server));
        assert!(poll_confirmation(&app.runtime, first.as_mut()).is_pending());
        app.agent_events(&ui);
        assert!(ui.get_prompt_agent());
        assert!(!ui.get_remember_agent());
        let checkbox = ElementHandle::find_by_accessible_label(
            &ui,
            "Не спрашивать для этого агента и сервера до выхода из NexSSH",
        )
        .next()
        .unwrap();
        checkbox.invoke_accessible_default_action();
        assert!(ui.get_remember_agent());
        app.answer(&ui, true);
        assert_eq!(
            poll_confirmation(&app.runtime, first.as_mut()),
            Poll::Ready(Ok(()))
        );
        assert!(!ui.get_prompt_agent());
        assert!(!ui.get_remember_agent());

        let mut remembered = Box::pin(controller.test_confirmation("Agent A", &server));
        assert_eq!(
            poll_confirmation(&app.runtime, remembered.as_mut()),
            Poll::Ready(Ok(()))
        );

        let other_server = Server {
            id: "other".into(),
            ..server.clone()
        };
        let mut other = Box::pin(controller.test_confirmation("Agent A", &other_server));
        assert!(poll_confirmation(&app.runtime, other.as_mut()).is_pending());
        drop(other);

        let mut denied = Box::pin(controller.test_confirmation("Agent B", &server));
        assert!(poll_confirmation(&app.runtime, denied.as_mut()).is_pending());
        app.agent_events(&ui);
        assert!(ui.get_prompt_agent());
        assert!(!ui.get_remember_agent());
        ui.set_remember_agent(true);
        app.answer(&ui, false);
        assert!(matches!(
            poll_confirmation(&app.runtime, denied.as_mut()),
            Poll::Ready(Err(_))
        ));
        let mut ask_again = Box::pin(controller.test_confirmation("Agent B", &server));
        assert!(poll_confirmation(&app.runtime, ask_again.as_mut()).is_pending());
    }

    #[test]
    #[cfg(debug_assertions)]
    fn quick_connect_selection_follows_mouse_and_keyboard() {
        use slint::platform::Key;

        let (ui, _app, _dir) = setup();
        ui.set_palette_servers(ModelRc::new(VecModel::from(vec![
            ServerRow {
                id: "first".into(),
                name: "First test server".into(),
                ..Default::default()
            },
            ServerRow {
                id: "second".into(),
                name: "Second test server".into(),
                nav: 1,
                top: 36,
                ..Default::default()
            },
        ])));
        ui.set_connection_double(true);
        ui.set_palette_groups(ui.get_palette_servers());
        let selected = Rc::new(RefCell::new(slint::SharedString::default()));
        let capture = Rc::clone(&selected);
        ui.on_connect_server(move |id| *capture.borrow_mut() = id);
        let capture = Rc::clone(&selected);
        ui.on_quick_connect(move |address| *capture.borrow_mut() = address);
        ui.invoke_show_quick_connect();

        let center = |label| {
            let item = ElementHandle::find_by_accessible_label(&ui, label)
                .next()
                .unwrap();
            let position = item.absolute_position();
            let size = item.size();
            slint::LogicalPosition::new(
                position.x + size.width / 2.0,
                position.y + size.height / 2.0,
            )
        };
        let window = ui.window();
        let key = |key: Key| {
            window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
            window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        };
        let second = center("Second test server");
        window.dispatch_event(WindowEvent::PointerMoved { position: second });
        window.dispatch_event(WindowEvent::PointerPressed {
            position: second,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerReleased {
            position: second,
            button: PointerEventButton::Left,
        });
        assert!(selected.borrow().is_empty());
        key(Key::Return);
        assert_eq!(*selected.borrow(), "second");
        key(Key::UpArrow);
        key(Key::Return);
        assert_eq!(*selected.borrow(), "first");
        ui.set_connection_double(false);
        window.dispatch_event(WindowEvent::PointerPressed {
            position: second,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerReleased {
            position: second,
            button: PointerEventButton::Left,
        });
        assert_eq!(*selected.borrow(), "second");

        let input = ElementHandle::find_by_accessible_label(&ui, "user@host:port или имя сервера")
            .next()
            .unwrap();
        input.set_accessible_value("test.example");
        key(Key::DownArrow);
        key(Key::UpArrow);
        key(Key::Return);
        assert_eq!(*selected.borrow(), "test.example");
    }

    #[test]
    #[cfg(debug_assertions)]
    fn terminal_search_opens_from_keyboard_and_updates_while_typing() {
        use slint::platform::Key;

        let (ui, mut app, _dir) = setup();
        let terminal = Arc::new(Mutex::new(Terminal::new(6, 40)));
        terminal
            .lock()
            .unwrap()
            .process(b"Alpha\r\nalpha\r\nAlphabet");
        app.tabs.push(Tab {
            token: 1,
            id: 0,
            title: "Search test".into(),
            address: String::new(),
            local: true,
            agent_commands_hidden: false,
            local_shell: None,
            server_id: None,
            status: SessionStatus::Connected,
            message: String::new(),
            terminal: Arc::clone(&terminal),
            prompts: VecDeque::new(),
            saved_target: serde_json::Value::Null,
            pending: None,
        });
        app.active = Some(0);
        ui.set_active_tab(0);
        let app = Rc::new(RefCell::new(app));
        bind_terminal_search(&ui, &app);
        ui.invoke_focus_terminal();

        let window = ui.window();
        let press = |text| window.dispatch_event(WindowEvent::KeyPressed { text });
        let release = |text| window.dispatch_event(WindowEvent::KeyReleased { text });
        press(Key::Control.into());
        press(Key::Shift.into());
        press("F".into());
        release("F".into());
        release(Key::Shift.into());
        release(Key::Control.into());
        assert!(ui.get_find_open());

        for key in ["find.caseSensitive", "find.wholeWord", "find.regex"] {
            let name = i18n::tr(key, "ru");
            let button = ElementHandle::find_by_accessible_label(&ui, &name)
                .next()
                .unwrap();
            let label = button
                .query_descendants()
                .match_id("Action::label")
                .find_first()
                .unwrap();
            assert_eq!(
                button.absolute_position(),
                label.absolute_position(),
                "{key}"
            );
            assert_eq!(button.size(), label.size(), "{key}");
        }

        let input = ElementHandle::find_by_element_id(&ui, "AppWindow::find-input")
            .next()
            .unwrap();
        input.set_accessible_value("alpha");
        assert_eq!(ui.get_find_status().count, 3);
        assert_eq!(ui.get_find_status().index, 3);
        press(Key::Return.into());
        release(Key::Return.into());
        assert_eq!(ui.get_find_status().index, 2);
        press(Key::Shift.into());
        press(Key::F3.into());
        release(Key::F3.into());
        release(Key::Shift.into());
        assert_eq!(ui.get_find_status().index, 3);

        press(Key::Escape.into());
        release(Key::Escape.into());
        assert!(!ui.get_find_open());
        assert!(terminal.lock().unwrap().selected().is_empty());
    }

    #[test]
    #[cfg(debug_assertions)]
    fn long_agent_prompt_keeps_confirmation_clickable() {
        let (ui, _app, _dir) = setup();
        ui.window().set_size(slint::LogicalSize::new(780.0, 480.0));
        ui.set_prompt_title("Agent confirmation".into());
        ui.set_prompt_accept_label("Confirm test".into());
        ui.set_prompt_detail(
            format!("{}\n{}", "Preview line\n".repeat(150), "x".repeat(500)).into(),
        );
        ui.set_prompt_visible(true);

        let accepted = Rc::new(std::cell::Cell::new(false));
        let clicked = Rc::clone(&accepted);
        ui.on_answer_prompt(move |value| clicked.set(value));
        let button = ElementHandle::find_by_accessible_label(&ui, "Confirm test")
            .next()
            .unwrap();
        let top_left = button.absolute_position();
        let size = button.size();
        assert!(top_left.y >= 0.0 && top_left.y + size.height <= 480.0);
        let position = slint::LogicalPosition::new(
            top_left.x + size.width / 2.0,
            top_left.y + size.height / 2.0,
        );
        let window = ui.window();
        window.dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        });
        assert!(accepted.get());
    }

    #[test]
    #[cfg(debug_assertions)]
    fn agent_commands_close_per_tab_and_reopen_from_session_menu() {
        let (ui, mut app, _dir) = setup();
        app.agent_events(&ui);
        for id in 1..=2 {
            app.tabs.push(Tab {
                token: id,
                id,
                title: format!("SSH {id}"),
                address: String::new(),
                local: false,
                agent_commands_hidden: false,
                local_shell: None,
                server_id: None,
                status: SessionStatus::Disconnected,
                message: String::new(),
                terminal: Arc::new(Mutex::new(Terminal::new(24, 80))),
                prompts: VecDeque::new(),
                saved_target: serde_json::Value::Null,
                pending: None,
            });
            app.agents.status.activity.push(crate::agents::Activity {
                id,
                at: 0,
                agent: "Test agent".into(),
                server_id: String::new(),
                server_name: String::new(),
                tool: "run_command".into(),
                detail: format!("echo {id}"),
                status: crate::agents::ActivityStatus::Done,
                session_id: Some(id),
                started_at: None,
                exit_code: Some(0),
                duration_ms: None,
                error: None,
            });
        }
        app.select(&ui, 0);
        app.tick(&ui);
        let app = Rc::new(RefCell::new(app));
        let state = Rc::clone(&app);
        let weak = ui.as_weak();
        ui.on_set_agent_commands_hidden(move |hidden| {
            state
                .borrow_mut()
                .set_agent_commands_hidden(&weak.unwrap(), hidden);
        });
        let click = |label| {
            ElementHandle::find_by_accessible_label(&ui, label)
                .next()
                .unwrap_or_else(|| panic!("Missing control: {label}"))
                .invoke_accessible_default_action();
        };
        let open_rows = ui.get_terminal_rows();
        assert!(ui.get_agent_commands().contains("echo 1"));

        click("Закрыть команды ИИ");
        let closed_rows = ui.get_terminal_rows();
        assert!(closed_rows > open_rows);
        {
            let mut app = app.borrow_mut();
            app.agents.status.activity[0].detail = "echo updated".into();
            app.refresh_agent_commands(&ui);
        }
        assert_eq!(ui.get_terminal_rows(), closed_rows);

        for (index, rows) in [(1, open_rows), (0, closed_rows)] {
            let mut app = app.borrow_mut();
            app.select(&ui, index);
            app.tick(&ui);
            assert_eq!(ui.get_terminal_rows(), rows);
        }

        ui.set_overlay("menu".into());
        click("Показать команды ИИ");
        assert_eq!(ui.get_terminal_rows(), open_rows);
        assert!(ui.get_agent_commands().contains("echo updated"));
    }

    #[test]
    #[cfg(debug_assertions)]
    fn compact_sidebar_fits_version_and_search_tooltip() {
        let (ui, _app, _dir) = setup();
        ui.set_sidebar_hidden(false);
        ui.set_compact_navigation(true);
        ui.set_version_number(env!("CARGO_PKG_VERSION").into());
        ui.set_update_offer(true);
        for width in [190.0, 212.0, 240.0] {
            ui.set_sidebar_width(width);
            let version = ElementHandle::find_by_element_id(&ui, "AppWindow::version-link")
                .next()
                .unwrap();
            assert!(version.absolute_position().x + version.size().width <= width - 38.0);
            ui.window().dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(18.0, 59.0),
            });
            let tip = ElementHandle::find_by_element_id(&ui, "AppWindow::tip-text")
                .next()
                .unwrap();
            assert!(tip.absolute_position().y > 82.0);
            assert!(tip.absolute_position().x + tip.size().width <= width);
        }
    }

    #[test]
    #[cfg(debug_assertions)]
    fn settings_tabs_fit_the_bar_in_both_languages() {
        let (ui, _app, _dir) = setup();
        ui.window().set_size(slint::LogicalSize::new(780.0, 480.0));
        ui.set_overlay("settings".into());
        ui.set_settings_section("about".into());
        let bar = ElementHandle::find_by_element_id(&ui, "SettingsDialog::section-bar")
            .next()
            .unwrap();
        for lang in ["ru", "en"] {
            i18n::apply(&ui, lang);
            let mut left = bar.absolute_position().x;
            let right = left + bar.size().width;
            for name in [
                "general",
                "interface",
                "terminal",
                "files",
                "keyboard",
                "agents",
                "backup",
                "about",
            ] {
                let label = i18n::tr(&format!("settings.{name}"), lang);
                let tab = ElementHandle::find_by_accessible_label(&ui, &label)
                    .find(|item| {
                        item.absolute_position().y >= bar.absolute_position().y
                            && item.absolute_position().y
                                < bar.absolute_position().y + bar.size().height
                    })
                    .unwrap_or_else(|| panic!("missing {label}"));
                assert!(tab.absolute_position().x >= left - 0.5, "{label}");
                left = tab.absolute_position().x + tab.size().width;
                assert!(
                    left <= right + 0.5,
                    "{label} extends beyond the settings bar"
                );
            }
        }
    }

    #[test]
    #[cfg(debug_assertions)]
    fn long_agent_history_keeps_settings_within_the_viewport_width() {
        let (ui, _app, _dir) = setup();
        ui.window().set_size(slint::LogicalSize::new(780.0, 740.0));
        ui.set_overlay("settings".into());
        ui.set_settings_agents_enabled(true);
        ui.set_settings_section("agents".into());
        ui.set_agents_activity("Short entry".into());

        let history = ElementHandle::find_by_element_id(&ui, "SettingsDialog::activity-log")
            .next()
            .unwrap();
        let viewport = ElementHandle::find_by_element_id(&ui, "SettingsDialog::scroll")
            .next()
            .unwrap();
        let expected = history.absolute_position().x;
        let short_height = history.size().height;
        ui.set_agents_activity(
            format!("{}\n{}", "Activity entry\n".repeat(200), "x".repeat(2000)).into(),
        );
        assert!(history.size().height > short_height);
        assert!(
            history.absolute_position().x + history.size().width
                <= viewport.absolute_position().x + viewport.size().width
        );
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(400.0, 260.0),
            delta_x: -250.0,
            delta_y: 0.0,
        });
        assert!((history.absolute_position().x - expected).abs() < 1.0);
    }

    #[test]
    #[cfg(debug_assertions)]
    fn copy_notice_fits_confirmation_and_wraps_long_text() {
        let (ui, _app, _dir) = setup();
        ui.window().set_size(slint::LogicalSize::new(780.0, 480.0));
        ui.invoke_show_copy_notice(i18n::tr("agents.copied", "ru").into());

        let caption = ElementHandle::find_by_element_id(&ui, "AppWindow::copy-caption")
            .next()
            .unwrap();
        let short_size = caption.size();
        assert!(short_size.width >= 107.0, "{short_size:?}");
        assert!(short_size.height < 30.0, "{short_size:?}");

        ui.invoke_show_copy_notice("Copied a long connection string. ".repeat(12).into());
        let long_size = caption.size();
        assert!(long_size.width > short_size.width);
        assert!(long_size.height > short_size.height);
        let position = caption.absolute_position();
        assert!(position.x >= 16.0 && position.x + long_size.width <= 764.0);
    }

    #[test]
    fn reordering_tabs_preserves_the_active_tab_and_does_not_connect() {
        let (ui, mut app, _dir) = setup();
        let tabs: Vec<_> = ["one", "two", "three"]
            .into_iter()
            .map(|name| {
                let server = app
                    .core
                    .store
                    .save_server(Server {
                        name: name.into(),
                        host: format!("{name}.example.invalid"),
                        ..Server::default()
                    })
                    .unwrap();
                serde_json::json!({"kind":"ssh", "title":name, "target":{"serverId":server.id}})
            })
            .collect();
        app.settings
            .set_value("lastTabs", serde_json::json!({"active":1, "tabs":tabs}));
        app.restore_tabs(&ui);
        let active = app.active().unwrap().token;
        app.reorder_tabs(0, 3);
        assert_eq!(app.active, Some(0));
        assert_eq!(app.active().unwrap().token, active);
        assert_eq!(app.tabs[2].title, "one");
        app.reorder_tabs(0, 2);
        assert_eq!(app.active, Some(1));
        assert_eq!(app.active().unwrap().token, active);
        app.reorder_tabs(2, 0);
        app.reorder_tabs(1, 1);
        app.reorder_tabs(1, 2);
        app.reorder_tabs(1, 4);
        app.reorder_tabs(3, 0);
        assert_eq!(app.active, Some(2));
        assert_eq!(app.active().unwrap().token, active);
        assert_eq!(app.tabs[0].title, "one");
        assert_eq!(app.tabs[1].title, "three");
        assert!(app.tabs.iter().all(|t| t.pending.is_some()));
        assert_eq!(app.core.sessions.session_count(), 0);
        app.snapshot_tabs(true);
        assert_eq!(app.settings.value["lastTabs"]["active"], 2);
        assert_eq!(app.settings.value["lastTabs"]["tabs"][2]["title"], "two");
    }

    #[test]
    fn restored_ssh_tabs_are_dormant_and_keep_the_original_server_target() {
        let (ui, mut app, _dir) = setup();
        let server = app
            .core
            .store
            .save_server(Server {
                name: "Restore test".into(),
                host: "example.invalid".into(),
                ..Server::default()
            })
            .unwrap();
        app.settings.set_value("lastTabs",serde_json::json!({"active":0,"tabs":[{"kind":"ssh","target":{"serverId":server.id},"title":"Restore test"}]}));
        app.restore_tabs(&ui);
        app.tick(&ui);
        assert_eq!(app.core.sessions.session_count(), 0);
        assert_eq!(app.tabs.len(), 1);
        assert!(app.tabs[0].pending.is_some());
        assert_eq!(ui.get_active_tab(), 0);
        assert_eq!(ui.get_active_state(), 0);
        app.snapshot_tabs(true);
        assert_eq!(
            app.settings.value["lastTabs"]["tabs"][0]["target"]["serverId"],
            server.id
        );
        app.close(&ui, 0);
        assert_eq!(app.core.sessions.session_count(), 0);
    }

    #[test]
    fn transfer_progress_and_completion_are_independent_of_editor_notices() {
        let (ui, mut app, _dir) = setup();
        app.files.transferring = true;
        ui.set_file_transfer_down(true);
        let (sender, receiver) = mpsc::channel();
        app.files.receiver = receiver;
        sender
            .send(crate::files::Event::TransferStarted("report.txt".into()))
            .unwrap();
        sender
            .send(crate::files::Event::Transfer {
                done: 50,
                total: 100,
            })
            .unwrap();
        sender
            .send(crate::files::Event::Message("editor notice".into()))
            .unwrap();
        app.file_events(&ui);
        assert!(app.files.transferring);
        assert!(ui.get_file_transfer_active());
        assert_eq!(ui.get_file_transfer_name(), "report.txt");
        assert_eq!(ui.get_file_transfer(), "50%");
        assert_eq!(ui.get_file_transfer_progress(), 0.5);
        sender
            .send(crate::files::Event::Finished {
                session: 1,
                result: Ok("C:/fixture/report.txt".into()),
                cancelled: false,
                copy_out: false,
            })
            .unwrap();
        app.file_events(&ui);
        assert!(!app.files.transferring);
        assert!(!ui.get_file_transfer_active());
        assert!(!ui.get_file_transfer_failed());
        assert_eq!(ui.get_file_transfer(), i18n::tr("files.done", "ru"));
        assert!(app.files.transfer_local.is_some());
    }

    #[test]
    fn file_prompts_keep_invalid_values_open_and_cancellation_changes_nothing() {
        let (ui, mut app, _dir) = setup();
        app.tabs.push(Tab {
            token: 1,
            id: 42,
            title: "Fixture".into(),
            address: "first@fixture".into(),
            local: false,
            agent_commands_hidden: false,
            local_shell: None,
            server_id: None,
            status: SessionStatus::Connected,
            message: String::new(),
            terminal: Arc::new(Mutex::new(Terminal::new(24, 80))),
            prompts: VecDeque::new(),
            saved_target: serde_json::Value::Null,
            pending: None,
        });
        app.active = Some(0);
        app.files.session = 42;
        app.files.path = "/home/test".into();
        app.files.entries.push(nexssh_core::sftp::Entry {
            name: "keep.txt".into(),
            kind: nexssh_core::sftp::EntryKind::File,
            link_to_dir: false,
            size: 10,
            modified: None,
            permissions: None,
            mode: Some(0o640),
        });
        app.file_action(&ui, "rename", "/home/test/keep.txt");
        assert!(ui.get_prompt_visible());
        let fields = ui.get_prompt_fields();
        let mut field = fields.row_data(0).unwrap();
        field.value = "../outside".into();
        fields.set_row_data(0, field);
        app.answer(&ui, true);
        assert!(ui.get_prompt_visible());
        assert!(matches!(app.dialog, Some(Dialog::File { session: 42, .. })));
        app.answer(&ui, false);
        assert!(!ui.get_prompt_visible());
        assert!(app.dialog.is_none());
        assert_eq!(app.files.entries[0].name, "keep.txt");
        app.file_action(&ui, "delete", "/home/test/keep.txt");
        assert!(ui.get_prompt_fields().row_count() == 0);
        app.answer(&ui, false);
        assert_eq!(app.files.entries.len(), 1);
        // A stale row from another directory cannot create a mutation prompt.
        app.file_action(&ui, "delete", "/elsewhere/keep.txt");
        assert!(!ui.get_prompt_visible());
    }

    #[test]
    fn file_drop_targets_connected_drawer_and_visible_folder() {
        let (ui, _app, _dir) = setup();
        ui.set_tabs(ModelRc::new(VecModel::from(vec![TabRow::default()])));
        ui.set_active_tab(0);
        ui.set_active_state(2);
        ui.set_files_open(true);
        ui.set_files_path("/home".into());
        ui.set_file_entries(ModelRc::new(VecModel::from(vec![
            crate::FileRow {
                path: "/home/docs".into(),
                folder: true,
                ..Default::default()
            },
            crate::FileRow {
                path: "/home/readme".into(),
                ..Default::default()
            },
        ])));
        assert_eq!(ui.invoke_file_drop_target(950., 145.), "/home/docs");
        assert_eq!(ui.invoke_file_drop_target(950., 172.), "/home");
        assert_eq!(ui.invoke_file_drop_target(450., 145.), "");
        assert_eq!(ui.invoke_file_drop_target(1155., 145.), "");
        #[cfg(debug_assertions)]
        {
            let terminal = ElementHandle::find_by_element_id(&ui, "AppWindow::surface")
                .next()
                .unwrap();
            let drawer = ElementHandle::find_by_element_id(&ui, "AppWindow::files-drawer")
                .next()
                .unwrap();
            for show_status in [false, true] {
                ui.set_show_status(show_status);
                assert_eq!(drawer.absolute_position().y, terminal.absolute_position().y);
                assert_eq!(drawer.size().height, terminal.size().height);
                assert_eq!(
                    drawer.absolute_position().x
                        - terminal.absolute_position().x
                        - terminal.size().width,
                    6.0,
                );
                let bottom = drawer.absolute_position().y + drawer.size().height;
                assert_eq!(ui.invoke_file_drop_target(950., bottom - 1.), "/home");
                assert_eq!(ui.invoke_file_drop_target(950., bottom), "");
            }
        }
        ui.set_files_loading(true);
        assert_eq!(ui.invoke_file_drop_target(950., 145.), "");
    }

    #[test]
    fn file_preferences_control_hidden_entries_and_keep_folders_first_when_descending() {
        let (ui, mut app, _dir) = setup();
        let entry = |name: &str, kind, size| nexssh_core::sftp::Entry {
            name: name.into(),
            kind,
            link_to_dir: false,
            size,
            modified: None,
            permissions: None,
            mode: None,
        };
        use nexssh_core::sftp::EntryKind::{Dir, File};
        app.files.path = "/home/test".into();
        app.files.entries = vec![
            entry(".env", File, 1),
            entry("small", File, 10),
            entry("large", File, 1000),
            entry("directory", Dir, 0),
        ];
        app.patch_setting(&ui, "filesSort", "size");
        app.patch_setting(&ui, "filesSortDesc", "true");
        let names = ui
            .get_file_entries()
            .iter()
            .map(|r| r.name.to_string())
            .collect::<Vec<_>>();
        assert_eq!(names, ["directory", "large", "small"]);
        app.patch_setting(&ui, "filesShowHidden", "true");
        assert_eq!(ui.get_file_entries().row_count(), 4);
        app.settings.flush().unwrap();
        let saved = Settings::load(&app.core.data_dir).unwrap();
        assert!(saved.boolean("filesShowHidden"));
        assert!(saved.boolean("filesSortDesc"));
        assert_eq!(saved.text("filesSort"), "size");
    }

    #[test]
    #[cfg(debug_assertions)]
    fn welcome_body_tracks_heading_center() {
        let (ui, _app, _dir) = setup();
        ui.set_active_tab(-1);
        for lang in ["ru", "en"] {
            i18n::apply(&ui, lang);
            for width in [780.0, 1180.0, 1688.0] {
                ui.window().set_size(slint::LogicalSize::new(width, 740.0));
                let center = |key| {
                    let label = i18n::tr(key, lang);
                    let item = ElementHandle::find_by_accessible_label(&ui, &label)
                        .next()
                        .unwrap_or_else(|| panic!("missing {label}"));
                    assert!(item.size().width > 0.0);
                    item.absolute_position().x + item.size().width / 2.0
                };
                assert!((center("home.welcome") - center("import.sshConfigWelcome")).abs() < 1.0);
            }
        }
    }

    #[test]
    #[cfg(debug_assertions)]
    fn renderer_settings_persist_reverse_and_confirm_safely() {
        let (ui, app, dir) = setup();
        let state = Rc::new(RefCell::new(app));
        assert!(!state.borrow().settings.boolean("gpuAcceleration"));
        ui.window().set_size(slint::LogicalSize::new(780., 480.));
        ui.set_settings_section("terminal".into());
        ui.set_overlay("settings".into());
        state.borrow().refresh_settings(&ui);
        let weak = ui.as_weak();
        let app = Rc::clone(&state);
        ui.on_settings_update(move |k, v| app.borrow_mut().patch_setting(&weak.unwrap(), &k, &v));
        let weak = ui.as_weak();
        let app = Rc::clone(&state);
        ui.on_settings_action(move |k, v| app.borrow_mut().setting_action(&weak.unwrap(), &k, &v));
        let item = |name| ElementHandle::find_by_accessible_label(&ui, name).next();
        let click = |name| {
            let button = item(name).unwrap_or_else(|| panic!("missing {name}"));
            let pos = button.absolute_position();
            assert!(pos.y > 0. && pos.y + button.size().height <= 480.);
            assert!(pos.x > 0. && pos.x + button.size().width <= 780.);
            button.invoke_accessible_default_action();
        };
        assert!(item("Перезапустить").is_none());
        click("GPU · Ускоренный");
        assert!(
            Settings::load(dir.path())
                .unwrap()
                .boolean("gpuAcceleration")
        );
        assert!(!ui.get_gpu_active());
        click("Перезапустить");
        assert!(matches!(
            state.borrow().dialog,
            Some(Dialog::RestartRenderer)
        ));
        state.borrow_mut().answer(&ui, false);
        assert!(!state.borrow().restart_requested);
        click("CPU · Экономичный");
        assert!(item("Перезапустить").is_none());
        assert!(
            !Settings::load(dir.path())
                .unwrap()
                .boolean("gpuAcceleration")
        );
        ui.set_gpu_active(true);
        click("Перезапустить");
        ui.set_file_transfer_active(true);
        state.borrow_mut().answer(&ui, true);
        assert!(!state.borrow().restart_requested);
        assert!(!ui.get_prompt_visible());
    }

    #[test]
    #[cfg(debug_assertions)]
    fn inactive_tab_close_stays_shown_under_pointer() {
        let (ui, _app, _dir) = setup();
        ui.set_tabs(ModelRc::new(VecModel::from(vec![TabRow::default(); 2])));
        ui.set_active_tab(0);
        let closed = Rc::new(std::cell::Cell::new(-1));
        let capture = closed.clone();
        ui.on_close_tab(move |index| capture.set(index));
        let buttons =
            ElementHandle::find_by_accessible_label(&ui, "Закрыть вкладку").collect::<Vec<_>>();
        assert_eq!(buttons.len(), 2);
        let shown = |n: usize| {
            buttons[n]
                .query_descendants()
                .match_type_name("Icon")
                .find_first()
                .is_some()
        };
        let origin = buttons[1].absolute_position();
        let position = slint::LogicalPosition::new(origin.x + 9., origin.y + 9.);
        let window = ui.window();
        window.dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(origin.x - 20., position.y),
        });
        assert!(shown(0) && shown(1));
        window.dispatch_event(WindowEvent::PointerMoved { position });
        assert!(shown(0) && shown(1));
        let button = PointerEventButton::Left;
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        assert!(shown(1));
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
        assert_eq!(closed.get(), 1);
        assert_eq!(ui.get_active_tab(), 0);
    }

    fn setup() -> (AppWindow, App, tempfile::TempDir) {
        i_slint_backend_testing::init_no_event_loop();
        let ui = AppWindow::new().unwrap();
        ui.show().unwrap();
        ui.window().set_size(slint::LogicalSize::new(1160.0, 740.0));
        let dir = tempfile::tempdir().unwrap();
        let core =
            Core::with_secrets(dir.path(), nexssh_core::secrets::Secrets::in_memory()).unwrap();
        let (sender, events) = mpsc::channel();
        i18n::init(&ui, "ru");
        crate::colors::init(&ui);
        let core = Arc::new(core);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let agents = crate::agents_ui::AgentUi::new(
            Arc::clone(&core),
            &runtime,
            &serde_json::json!({"agentsEnabled":false}),
        );
        let app = App {
            hub: Default::default(),
            tunnel: secure_tunnel::Tunnel::new(
                Arc::clone(&core),
                Arc::clone(&agents.controller),
                false,
            ),
            agents,
            files: crate::files::Files::new(&core),
            metrics: crate::metrics::Monitor::default(),
            startup_cwd: None,
            settings: Settings::memory(dir.path()),
            services: services::Services::new(Arc::clone(&core)),
            core,
            runtime,
            sender,
            events,
            tabs: vec![],
            active: None,
            next_token: 1,
            filter: String::new(),
            collapsed: HashSet::new(),
            dialog: None,
            tabs_dirty: true,
            restart_requested: false,
            server_editor: crate::server_editor::Editor::default(),
        };
        (ui, app, dir)
    }

    fn local_target() -> Target {
        #[cfg(windows)]
        let command = nexssh_core::LocalCommand {
            program: "cmd.exe".into(),
            args: vec!["/d".into(), "/q".into()],
            env: vec![],
            cwd: None,
        };
        #[cfg(not(windows))]
        let command = nexssh_core::LocalCommand {
            program: "/bin/sh".into(),
            args: vec![],
            env: vec![("TERM".into(), "xterm-256color".into())],
            cwd: None,
        };
        Target::Local {
            command,
            title: "Test shell".into(),
        }
    }

    #[test]
    fn local_session_sends_input_renders_output_resizes_and_closes() {
        let (ui, mut app, _dir) = setup();
        app.start(&ui, local_target());
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut typed = false;
        loop {
            app.tick(&ui);
            let tab = app.active().unwrap();
            let screen = tab.terminal.lock().unwrap().parser.screen().contents();
            if !typed && tab.status == SessionStatus::Connected && !screen.is_empty() {
                #[cfg(windows)]
                let line = b"set /a 12345*3\r".to_vec();
                #[cfg(not(windows))]
                let line = b"echo $((12345*3))\r".to_vec();
                app.write(&ui, line);
                typed = true;
            }
            if screen.contains("37035") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "No command result; screen={screen:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(ui.get_tabs().row_count(), 1);
        assert!(ui.get_cells().row_count() > 0);
        {
            let mut terminal = app.active().unwrap().terminal.lock().unwrap();
            terminal.find("37035", true, true, false, 0);
            assert_eq!(terminal.find_status().count, 1);
            assert_eq!(terminal.selected(), "37035");
            terminal.end_find();
        }
        ui.window().set_size(slint::LogicalSize::new(1000.0, 600.0));
        app.tick(&ui);
        let screen_size = app
            .active()
            .unwrap()
            .terminal
            .lock()
            .unwrap()
            .parser
            .screen()
            .size();
        assert_eq!(screen_size.1.get() as i32, ui.get_terminal_cols());
        app.close(&ui, 0);
        app.tick(&ui);
        assert_eq!(ui.get_active_tab(), -1);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.core.sessions.session_count() > 0 {
            assert!(Instant::now() < deadline, "Local shell was not released");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn hiding_the_window_keeps_terminal_size_and_existing_output() {
        let (ui, mut app, _dir) = setup();
        let terminal = Arc::new(Mutex::new(Terminal::new(24, 80)));
        terminal
            .lock()
            .unwrap()
            .process(b"KEEP_THIS_TERMINAL_OUTPUT");
        app.tabs.push(Tab {
            token: 1,
            id: 0,
            title: "Test".into(),
            address: "Test shell".into(),
            local: true,
            agent_commands_hidden: false,
            local_shell: None,
            server_id: None,
            status: SessionStatus::Connected,
            message: String::new(),
            terminal: Arc::clone(&terminal),
            prompts: VecDeque::new(),
            saved_target: serde_json::Value::Null,
            pending: None,
        });
        app.active = Some(0);
        app.tick(&ui);
        let size = terminal.lock().unwrap().parser.screen().size();
        ui.hide().unwrap();
        ui.window().set_size(slint::LogicalSize::new(1.0, 1.0));
        app.tick(&ui);
        assert_eq!(terminal.lock().unwrap().parser.screen().size(), size);
        assert!(
            terminal
                .lock()
                .unwrap()
                .parser
                .screen()
                .contents()
                .contains("KEEP_THIS_TERMINAL_OUTPUT")
        );
        ui.window().set_size(slint::LogicalSize::new(1160.0, 740.0));
        ui.show().unwrap();
        app.tick(&ui);
        assert!(
            terminal
                .lock()
                .unwrap()
                .parser
                .screen()
                .contents()
                .contains("KEEP_THIS_TERMINAL_OUTPUT")
        );
    }

    #[test]
    fn filters_saved_servers_by_group_and_address() {
        let (ui, mut app, _dir) = setup();
        app.core
            .store
            .save_server(Server {
                name: "Production".into(),
                host: "example.org".into(),
                group: "Infrastructure".into(),
                ..Server::default()
            })
            .unwrap();
        app.filter = "infrastructure".into();
        app.servers(&ui);
        assert_eq!(ui.get_servers().row_count(), 1);
        app.filter = "missing".into();
        app.servers(&ui);
        assert_eq!(ui.get_grouped_servers().row_count(), 0);
        assert_eq!(ui.get_servers().row_count(), 1);
        assert_eq!(ui.get_home_servers().row_count(), 2);
        app.filter.clear();
        app.collapsed.insert("Infrastructure".into());
        app.servers(&ui);
        assert!(ui.get_grouped_servers().row_data(0).unwrap().collapsed);
        assert!(ui.get_grouped_servers().row_data(1).unwrap().hidden);
        assert!(!ui.get_home_servers().row_data(1).unwrap().hidden);
    }

    #[test]
    fn background_auth_waits_for_its_tab_and_closing_it_clears_secret_fields() {
        let (ui, mut app, _dir) = setup();
        for token in 1..=2 {
            app.tabs.push(Tab {
                token,
                id: token,
                title: format!("Tab {token}"),
                address: format!("test@host{token}"),
                local: false,
                agent_commands_hidden: false,
                local_shell: None,
                server_id: None,
                status: SessionStatus::Connecting,
                message: String::new(),
                terminal: Arc::new(Mutex::new(Terminal::new(24, 80))),
                prompts: VecDeque::new(),
                saved_target: serde_json::Value::Null,
                pending: None,
            });
        }
        app.select(&ui, 1);
        app.sender
            .send((
                1,
                SessionEvent::Prompt {
                    id: 7,
                    prompt: Prompt::Password {
                        user: "test".into(),
                        host: "example.org".into(),
                        can_remember: false,
                        error: None,
                    },
                },
            ))
            .unwrap();
        app.tick(&ui);
        assert!(!ui.get_prompt_visible());
        app.select(&ui, 0);
        app.tick(&ui);
        assert!(ui.get_prompt_visible());
        assert!(ui.get_prompt_fields().row_data(0).unwrap().secret);
        app.close(&ui, 0);
        app.tick(&ui);
        assert!(!ui.get_prompt_visible());
        assert_eq!(ui.get_prompt_fields().row_count(), 0);
        assert_eq!(app.active().unwrap().token, 2);
    }
}
