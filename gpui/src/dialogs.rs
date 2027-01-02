#[path = "activity.rs"]
pub(crate) mod activity;
#[path = "panels.rs"]
pub(crate) mod panels;
#[path = "pickers.rs"]
pub(crate) mod pickers;
pub(crate) mod s3;
mod secret;
mod extension_dialog;
#[path = "server_form.rs"]
mod server_form;
mod session_tools;
use super::*;
use crate::i18n::ui;
use gpui::prelude::*;
use layout::{icon, row};
#[derive(Clone)]
pub enum Kind {
    Extension(String,String,Vec<(String,String,bool)>),
    S3(s3::Page),
    RemoteEdit(files::EditRequest),
    Permission(Box<agents::Request>),
    InstallUpdate,
    WhatsNew(String),
    RenewToken,
    RemoveTunnel,
    ForgetTunnel,
    Activity,
    Quick,
    Edit(Box<Server>),
    Delete(String),
    Auth(u64, Prompt),
    Paste(SessionId, String),
    Search,
    Settings,
    NewTab,
    Shell,
    Log,
    Forward,
    Folder,
    FileMenu(String),
    Mode(String),
    Upload,
    Download(String),
    Rename(String),
    Remove(String),
    Backup,
    Load,
    Restore(Arc<nexssh_core::backup::Backup>),
    Group(String),
    CloneGroup(String, bool),
    Ungroup(String),
    History,
    Tabs,
    ServerTabs(String),
    TabOptions(SessionId),
    Session,
    Quit,
    RestoreTabs,
}
pub struct Modal {
    pub(crate) profiles:nexssh_extensions::knowledge::Bindings,
    native_view: bool,
    pub(crate) remote_qr: bool,
    pub kind: Kind,
    title: String,
    body: String,
    pub(super) fields: Vec<(String, Entity<InputState>)>,
    pub(crate) error: String,
    remember: bool,
    grant_all: bool,
    pub(super) ai_find: bool,
    remember_close: bool,
    pub(crate) anchor: Option<Point<Pixels>>,
    can_remember: bool,
    search_flags: [bool; 3],
    secrets: std::collections::HashMap<usize, secret::Entry>,
    s3_reuse: bool,
    pub(crate) page: usize,
    scroll: ScrollHandle,
    connect_after: bool,
    focused: Option<usize>,
    pub(crate) pick: Option<pickers::Popup>,
    association: String,
    notification_scope: String,
    pub(crate) return_modal: Option<Box<Modal>>,
    agent_section: usize,
    agent_client: usize,
    agent_token: Option<zeroize::Zeroizing<String>>,
    forwards: Vec<server_form::Forward>,
    forget: [bool; 2],
    has_secret: [bool; 2],
    keys: Vec<nexssh_core::keys::KeyInfo>,
}
impl Modal {
    pub fn prompt_id(&self) -> Option<u64> {
        if let Kind::Auth(id, _) = self.kind {
            Some(id)
        } else {
            None
        }
    }
    fn button(&self) -> &'static str {
        match &self.kind {
            Kind::RemoteEdit(req) => req.label(),
            Kind::Quick => ui("server.connect"),
            Kind::Edit(_) => ui("common.save"),
            Kind::Delete(_) | Kind::Remove(_) => ui("common.delete"),
            Kind::Paste(..) => ui("terminal.paste"),
            Kind::Search => ui("gpui.next"),
            Kind::Auth(
                _,
                Prompt::HostKey {
                    check: HostKeyStatus::Revoked,
                    ..
                },
            ) => "",
            Kind::Auth(_, Prompt::HostKey { .. }) => ui("gpui.trust"),
            Kind::S3(_)
            | Kind::Activity
            | Kind::Settings
            | Kind::NewTab
            | Kind::Shell
            | Kind::WhatsNew(_)
            | Kind::Log => "",
            Kind::Backup => ui("gpui.copy"),
            Kind::Load => ui("files.openItem"),
            Kind::Restore(_) => ui("gpui.replaceServers"),
            Kind::Group(_) => ui("common.save"),
            Kind::CloneGroup(..) => ui("gpui.copy"),
            Kind::Ungroup(_) => ui("gpui.removeGroup"),
            Kind::FileMenu(_)
            | Kind::Tabs
            | Kind::ServerTabs(_)
            | Kind::TabOptions(_)
            | Kind::Session => "",
            Kind::Permission(_) => ui("agents.ask.allow"),
            Kind::InstallUpdate => ui("update.install"),
            Kind::RenewToken => ui("files.create"),
            Kind::RemoveTunnel | Kind::ForgetTunnel => ui("common.delete"),
            Kind::Quit => ui("gpui.closeAll"),
            Kind::RestoreTabs => ui("window.restore"),
            Kind::History => ui("common.save"),
            Kind::Upload => ui("files.upload"),
            Kind::Download(_) => ui("files.download"),
            _ => ui("common.continue"),
        }
    }
}
impl Client {
    pub fn next_prompt(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.queue_requests(w, cx);
    }
    pub fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.hide_secret(w, cx);
        if matches!(self.modal.as_ref().map(|m| &m.kind), Some(Kind::Activity)) {
            self.close_activity(w, cx);
            return;
        }

        if let Some(m) = self.modal.take() {
            if let Some(parent) = m.return_modal {
                self.modal = Some(*parent);
                w.focus(&self.focus);
                cx.notify();
                return;
            }
            if matches!(m.kind, Kind::RestoreTabs) {
                self.restore_pinned(w, cx)
            }
            if let Kind::Permission(req) = &m.kind {
                self.integration.controller.answer(req.id, false, false)
            }
            if let Some(id) = m.prompt_id() {
                self.pending.retain(|p| p.1 != id);
                let _ = self.core.sessions.answer(id, PromptReply::Cancel);
            }
            if m.ai_find {
                self.stop_find_ai();
            }
            if matches!(m.kind, Kind::Search)
                && !m.ai_find
                && let Some(tab) = self.current()
            {
                tab.term.lock().unwrap().end_find()
            }
        }
        w.focus(&self.focus);
        self.next_prompt(w, cx);
        cx.notify()
    }
    pub(crate) fn dialog(&mut self, kind: Kind, w: &mut Window, cx: &mut Context<Self>) {
        self.hide_secret(w, cx);
        self.add_hover = false;
        self.sync_keyboard(w, cx);
        let mut fields = Vec::new();
        let mut secrets = std::collections::HashMap::new();
        let mut field = |name: &str, value: &str, secret: bool| {
            let entity = cx.new(|cx| {
                let state = InputState::new(w, cx);
                let state = if matches!(kind, Kind::Log) {
                    state.multi_line(true)
                } else if matches!(kind, Kind::Edit(_)) && fields.len() == 11 {
                    state.auto_grow(2, 5)
                } else {
                    state.masked(secret)
                };
                state.default_value(value.to_owned())
            });
            if secret {
                secrets.insert(fields.len(), secret::Entry::default());
            }
            fields.push((name.to_owned(), entity));
        };
        let mut body = String::new();
        let mut can_remember = false;
        let lang = if self.english { "en" } else { "ru" };
        let title = match &kind {
            Kind::Extension(_,_,inputs) => {
                for (id,value,_) in inputs {field(id,value,false);}
                "Extension"
            }
            Kind::RemoteEdit(req) => {
                body = req.description();
                if req.password {
                    field(ui("edit.passwordTitle"), "", true);
                }
                req.title()
            }
            Kind::S3(page) => {
                self.s3.fields(page, &mut field, self.english);
                "S3"
            }
            Kind::Permission(req) => {
                can_remember = req.can_remember;
                let tool = match req.tool.as_str() {
                    agents::local::TOOL => i18n::tr("agents.localRun", lang),
                    agents::INTERACTIVE_APPROVAL => i18n::tr("agents.interactiveRun", lang),
                    "s3_upload" => self
                        .tr("Загрузить локальный файл в S3", "Upload a local file to S3")
                        .into(),
                    "s3_download" => self
                        .tr(
                            "Скачать файл из S3 в Загрузки",
                            "Download S3 file to Downloads",
                        )
                        .into(),
                    "s3_delete_object" => self
                        .tr(
                            "Удалить объект S3 без возможности отмены",
                            "Delete S3 object permanently",
                        )
                        .into(),
                    "s3_create_text" => self
                        .tr("Создать текстовый файл в S3", "Create text file in S3")
                        .to_owned(),
                    _ => req.tool.clone(),
                };
                body = format!(
                    "{} · {}{}\n{}\n{}\n{}",
                    req.agent,
                    req.server_name,
                    self.tab_label(req.tab),
                    tool,
                    req.detail,
                    req.preview.as_deref().unwrap_or_default()
                );
                if req.remembers_by_name {
                    body.push_str(&format!("\n{}", i18n::tr("agents.tabByName", lang)))
                }
                self.tr("Запрос ИИ-агента", "AI agent request")
            }
            Kind::RenewToken => {
                body = i18n::tr("agents.newTokenConfirm", lang);
                self.tr("Создать новый токен?", "Create new token?")
            }
            Kind::RemoveTunnel => self.tr(
                "Удалить клиент или отвязать выбранный путь?",
                "Remove the client or unlink its path?",
            ),
            Kind::ForgetTunnel => self.tr(
                "Удалить сохранённые данные туннеля?",
                "Forget saved tunnel credentials?",
            ),
            Kind::Edit(s) => {
                field(ui("editor.name"), &s.name, false);
                field(ui("editor.host"), &s.host, false);
                field(ui("editor.port"), &s.port.to_string(), false);
                field(ui("editor.user"), &s.user, false);
                field(ui("editor.group"), &s.group, false);
                field(
                    ui("editor.privateKey"),
                    s.identity_file.as_deref().unwrap_or_default(),
                    false,
                );
                field(
                    ui("gpui.jump"),
                    &s.jump_host
                        .as_ref()
                        .map(|id| {
                            self.core
                                .store
                                .find(id)
                                .map_or_else(|| id.clone(), |s| s.name)
                        })
                        .unwrap_or_default(),
                    false,
                );
                field(
                    ui("gpui.jumpUser"),
                    s.jump_user.as_deref().unwrap_or_default(),
                    false,
                );
                field(
                    ui("gpui.sftpFolder"),
                    s.sftp_root.as_deref().unwrap_or_default(),
                    false,
                );
                field(
                    ui("editor.keepalive"),
                    &s.keepalive_secs.map(|x| x.to_string()).unwrap_or_default(),
                    false,
                );
                field(
                    ui("editor.timeout"),
                    &s.connect_timeout_secs
                        .map(|x| x.to_string())
                        .unwrap_or_default(),
                    false,
                );
                field(
                    ui("gpui.startup"),
                    s.startup_commands.as_deref().unwrap_or_default(),
                    false,
                );
                field("password", "", true);
                field("jump_password", "", true);
                if s.id.is_empty() {
                    self.tr("Новый сервер", "New server")
                } else {
                    self.tr("Изменить сервер", "Edit server")
                }
            }
            Kind::Delete(id) => {
                body = self
                    .core
                    .store
                    .get(id)
                    .map(|s| s.destination())
                    .unwrap_or_default();
                ui("gpui.deleteServer")
            }
            Kind::Quick => {
                field("user@host:port", "", false);
                ui("home.quickConnect")
            }
            Kind::Auth(_, prompt) => match prompt {
                Prompt::HostKey {
                    host,
                    port,
                    key_type,
                    fingerprint,
                    check,
                } => {
                    can_remember = !matches!(check, HostKeyStatus::Revoked);
                    body = format!(
                        "{host}:{port}\n{key_type}\n{fingerprint}\n\n{}",
                        ui("gpui.verifyKey")
                    );
                    match check {
                        HostKeyStatus::Changed {
                            known_fingerprint, ..
                        } => {
                            body.push_str(&format!(
                                "\n{}\n{known_fingerprint}",
                                ui("gpui.previousKey")
                            ));
                            ui("gpui.changedKey")
                        }
                        HostKeyStatus::Revoked => ui("gpui.revokedKey"),
                        _ => ui("gpui.hostKey"),
                    }
                }
                Prompt::User {
                    host, suggestion, ..
                } => {
                    body = host.clone();
                    field(ui("editor.user"), suggestion, false);
                    ui("gpui.login")
                }
                Prompt::Password {
                    user,
                    host,
                    can_remember: save,
                    error,
                } => {
                    can_remember = *save;
                    body = format!("{user}@{host}\n{}", error.as_deref().unwrap_or_default());
                    field(ui("auth.password"), "", true);
                    ui("gpui.login")
                }
                Prompt::Passphrase {
                    key_path,
                    can_remember: save,
                    error,
                } => {
                    can_remember = *save;
                    body = format!("{key_path}\n{}", error.as_deref().unwrap_or_default());
                    field(ui("gpui.passphrase"), "", true);
                    ui("editor.privateKey")
                }
                Prompt::KeyboardInteractive {
                    host,
                    name,
                    instructions,
                    prompts,
                } => {
                    body = format!("{host}\n{name}\n{instructions}");
                    for p in prompts {
                        field(&p.text, "", !p.echo)
                    }
                    ui("gpui.login")
                }
                Prompt::Sudo {
                    can_remember: eligible,
                    agent,
                    server,
                    host,
                    user,
                    command,
                } => {
                    body = format!(
                        "{agent} · {server} ({user}@{host})\n\n{}",
                        i18n::tr("agents.sudo.session", lang)
                    );
                    if let Kind::Auth(pid, _) = &kind {
                        body.push_str(
                            &self.tab_label(self.pending.iter().find(|p| p.1 == *pid).map(|p| p.0)),
                        );
                    }
                    can_remember = *eligible;
                    field(&i18n::tr("agents.sudo.command", lang), command, false);
                    field(&i18n::tr("agents.sudo.password", lang), "", true);
                    self.tr("Подтверждение sudo", "Confirm sudo")
                }
            },
            Kind::Paste(_, s) => {
                body = s.chars().take(2000).collect();
                if s.chars().count() > 2000 {
                    body.push_str("\n…")
                }
                ui("gpui.pasteLines")
            }
            Kind::WhatsNew(notes) => {
                body = notes.clone();
                self.tr(
                    concat!("Что нового в NexSSH ", env!("CARGO_PKG_VERSION")),
                    concat!("What’s new in NexSSH ", env!("CARGO_PKG_VERSION")),
                )
            }
            Kind::InstallUpdate => {
                body = i18n::tr(
                    "update.confirmMessage",
                    if self.english { "en" } else { "ru" },
                );
                self.tr("Установить обновление?", "Install update?")
            }
            Kind::Search => {
                let seed = self
                    .current()
                    .map(|t| t.term.lock().unwrap().selected())
                    .filter(|s| s.len() <= 1024 && !s.contains(['\n', '\r']))
                    .unwrap_or_default();
                field(ui("find.placeholder"), &seed, false);
                ui("gpui.searchTerminal")
            }
            Kind::Settings => {
                #[cfg(windows)]
                {
                    // A Windows sign-in launch uses the default profile, not a temporary one.
                    self.start_with_windows = None;
                    if !self.smoke
                        && std::env::var_os("NEXSSH_DATA_DIR").is_none_or(|v| v.is_empty())
                    {
                        match crate::startup::enabled() {
                            Ok(enabled) => self.start_with_windows = Some(enabled),
                            Err(e) => self.notice = e.to_string(),
                        }
                    }
                }
                self.sync_options();
                for key in [
                    "localShellCommand",
                    "editorCommand",
                    "agentsPort",
                    "highlightColors.error",
                    "highlightColors.warning",
                    "highlightColors.ok",
                    "highlightColors.info",
                    "highlightColors.debug",
                    "highlightColors.address",
                ] {
                    let val = self.options.get(key).cloned().unwrap_or_default();
                    field(
                        key,
                        &val.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| val.to_string()),
                        false,
                    );
                }
                field("backup.password", "", true);
                field("backup.passwordRepeat", "", true);
                field("extensions", "", false);
                field("associationCommand", "", false);
                field("tunnel-id", &self.integration.state.id, true);
                field("tunnel-key", "", true);
                for rule in self.options.value["editorAssociations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    field("rule", rule["command"].as_str().unwrap_or_default(), false)
                }
                field("settings-search", "", false);
                field("shortcut-search", "", false);
                ui("nav.settings")
            }
            Kind::Activity | Kind::Shell | Kind::NewTab => "",
            Kind::Log => {
                if let Some(t) = self.current() {
                    field(
                        "",
                        &t.log.iter().cloned().collect::<Vec<_>>().join("\n"),
                        false,
                    )
                }
                self.tr("История подключения", "Connection history")
            }
            Kind::Forward => {
                field(ui("gpui.forwardType"), "L", false);
                field(ui("gpui.address"), "127.0.0.1", false);
                field(ui("editor.port"), "", false);
                field(ui("gpui.targetHost"), "127.0.0.1", false);
                field(ui("gpui.targetPort"), "", false);
                ui("editor.forwarding")
            }
            Kind::FileMenu(file) => {
                body = file.clone();
                ui("gpui.file")
            }
            Kind::Mode(file) => {
                body = file.clone();
                let mode = self
                    .files
                    .as_ref()
                    .and_then(|f| f.entries.iter().find(|e| e.name == sftp::base_name(file)))
                    .and_then(|e| e.mode)
                    .map(|m| format!("{:03o}", m & 0o7777))
                    .unwrap_or_default();
                field(ui("gpui.permissions"), &mode, false);
                ui("gpui.filePermissions")
            }
            Kind::Folder => {
                field(ui("editor.name"), "", false);
                ui("gpui.createFolder")
            }
            Kind::Upload => {
                field(ui("gpui.localPath"), "", false);
                ui("gpui.uploadTo")
            }
            Kind::Download(path) => {
                body = path.clone();
                field(
                    ui("gpui.localFolder"),
                    &sftp::download_dir().to_string_lossy(),
                    false,
                );
                ui("gpui.downloadFrom")
            }
            Kind::Rename(path) => {
                field(ui("gpui.newName"), &sftp::base_name(path), false);
                ui("files.renameTitle")
            }
            Kind::Remove(path) => {
                body = path.clone();
                ui("gpui.removeRemote")
            }
            Kind::Backup => {
                body = ui("gpui.passwordHint").into();
                field(ui("files.newFile"), "", false);
                field(ui("gpui.backupPassword"), "", true);
                ui("settings.backup")
            }
            Kind::History => {
                field(ui("files.newFile"), "", false);
                ui("gpui.saveHistory")
            }
            Kind::TabOptions(_) => "",
            Kind::Session => ui("gpui.session"),
            Kind::Tabs | Kind::ServerTabs(_) => ui("palette.sectionTabs"),
            Kind::RestoreTabs => {
                body = self
                    .tr(
                        "Восстановить вкладки из прошлого запуска с выбранным режимом подключения?",
                        "Restore the previous tabs with your chosen connection mode?",
                    )
                    .into();
                self.tr("Восстановить вкладки", "Restore tabs")
            }
            Kind::Quit => self.tr("Закрыть NexSSH?", "Close NexSSH?"),
            Kind::Load => {
                field(ui("gpui.backupFile"), "", false);
                ui("gpui.openBackup")
            }
            Kind::Restore(data) => {
                let info = data.summary();
                body = ui("gpui.restoreWarning")
                    .replace("{servers}", &info.servers.to_string())
                    .replace("{groups}", &info.groups.to_string());

                if info.passwords {
                    field(ui("gpui.backupPassword"), "", true);
                }
                field(ui("gpui.typeYes"), "", false);
                ui("gpui.restoreServers")
            }
            Kind::CloneGroup(name, members) => {
                field(
                    ui("gpui.newGroupName"),
                    &format!("{name} — {}", ui("gpui.copySuffix")),
                    false,
                );
                if *members {
                    body = ui("gpui.cloneWarning").into();
                    ui("navigation.groupCopy")
                } else {
                    ui("gpui.cloneGroup")
                }
            }
            Kind::Group(name) => {
                field(ui("editor.group"), name, false);
                if name.is_empty() {
                    ui("gpui.newGroup")
                } else {
                    ui("group.renameTitle")
                }
            }
            Kind::Ungroup(name) => {
                body = ui("gpui.keepServers").replace("{name}", name);
                ui("gpui.removeGroupTitle")
            }
        };
        for (i, (_, input)) in fields.iter().enumerate() {
            cx.subscribe_in(input, w, move |v, input, e: &InputEvent, w, cx| {
                if v.modal
                    .as_ref()
                    .and_then(|m| m.fields.get(i))
                    .is_none_or(|(_, f)| f != input)
                {
                    return;
                }
                if matches!(e, InputEvent::Focus) {
                    v.sync_keyboard(w, cx);
                }
                if matches!(e, InputEvent::Change) {
                    if i == 13
                        && v.modal
                            .as_ref()
                            .is_some_and(|m| matches!(m.kind, Kind::Settings))
                    {
                        v.hide_secret(w, cx);
                    }
                    if let Some(m) = v.modal.as_mut()
                        && let Some(entry) = m.secrets.get_mut(&i)
                    {
                        entry.edited(
                            input.read(cx).text().len() == 0,
                            m.focused == Some(i) && v.held_secret.as_ref() != Some(input),
                        );
                        cx.notify();
                    }
                }
                if matches!(e, InputEvent::Focus | InputEvent::Blur)
                    && let Some(m) = v.modal.as_mut()
                {
                    if matches!(e, InputEvent::Focus) {
                        m.focused = Some(i)
                    } else if m.focused == Some(i) {
                        m.focused = None
                    }
                    cx.notify()
                }
                if matches!(e, InputEvent::Change)
                    && v.modal
                        .as_ref()
                        .is_some_and(|m| matches!(m.kind, Kind::Search))
                {
                    v.search(0, cx)
                }
                if matches!(e, InputEvent::Change)
                    && let Some(m) = v.modal.as_mut()
                    && matches!(m.kind, Kind::Quick)
                {
                    m.page = 0;
                    m.scroll.set_offset(point(px(0.), px(0.)));
                    cx.notify()
                }
                if let Some(m) = v.modal.as_mut() {
                    if matches!(m.kind, Kind::S3(s3::Page::Form)) && matches!(e, InputEvent::Change)
                    {
                        if i == 3 {
                            m.s3_reuse = false
                        }
                        m.error.clear();
                        v.s3.clear_status();
                        cx.notify()
                    }
                    if matches!(m.kind, Kind::Settings) {
                        if matches!(e, InputEvent::Change) && m.fields[i].0 == "shortcut-search" {
                            m.scroll.set_offset(point(px(0.), px(0.)));
                        }
                        if i == 13 && matches!(e, InputEvent::Change) {
                            // A revealed key belongs to the previous tunnel ID.
                            m.fields[14].1.update(cx, |f, cx| {
                                f.set_masked(true, w, cx);
                                f.set_value("", w, cx);
                            });
                        }
                        if i >= 15 && m.fields[i].0 == "rule" && matches!(e, InputEvent::Change) {
                            if let Some(rule) =
                                v.options.value["editorAssociations"].get_mut(i - 15)
                            {
                                rule["command"] = input.read(cx).value().to_string().into();
                                v.save()
                            }
                            return;
                        }
                        if i >= 9 {
                            cx.notify();
                            return;
                        }
                        if matches!(e, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                            let key = m.fields[i].0.clone();
                            v.patch(&key, &input.read(cx).value());
                            cx.notify();
                        }
                        return;
                    }
                    if matches!(m.kind, Kind::Edit(_)) && matches!(e, InputEvent::Change) {
                        if i == 1 {
                            let host = input.read(cx).value();
                            let hint = if host.is_empty() {
                                "web-01".to_string()
                            } else {
                                host.to_string()
                            };
                            m.fields[0]
                                .1
                                .update(cx, |field, cx| field.set_placeholder(hint, w, cx))
                        }
                        m.error.clear();
                        cx.notify()
                    }
                }
                if matches!(e, InputEvent::PressEnter { .. })
                    && !(i == 11
                        && v.modal
                            .as_ref()
                            .is_some_and(|m| matches!(m.kind, Kind::Edit(_))))
                {
                    v.submit(w, cx)
                }
            })
            .detach();
        }
        let edit = matches!(kind, Kind::Edit(_));
        match &kind {
            Kind::Edit(s) => {
                self.links.color = self.options.value["markers"]["server"][&s.id]
                    .as_str()
                    .unwrap_or_default()
                    .into()
            }
            Kind::Group(group) => {
                self.links.color = self.options.value["markers"]["group"][group]
                    .as_str()
                    .unwrap_or_default()
                    .into()
            }
            _ => {}
        }
        if let Kind::Edit(s) = &kind {
            self.links.allow_ai_start =
                self.options.value["connectionRules"]["agentStartup"][&s.id] == true;
            self.links.editing = connections::specific(&self.options.value, &s.id);
            self.links.expanded = false;
        }
        if matches!(kind, Kind::Quit) {
            self.links.exit.clear();
        }
        if edit {
            let lang = if self.english { "en" } else { "ru" };
            for (i, key) in [
                (0, "web-01"),
                (1, "editor.hostPlaceholder"),
                (3, "editor.userPlaceholder"),
                (4, "group.production"),
                (5, "~/.ssh/id_ed25519"),
                (6, "editor.jumpPlaceholder"),
                (7, "editor.userPlaceholder"),
                (8, "~"),
                (9, "30"),
                (10, "15"),
            ] {
                let placeholder = i18n::tr(key, lang);
                fields[i]
                    .1
                    .update(cx, |field, cx| field.set_placeholder(placeholder, w, cx))
            }
        }
        if matches!(kind, Kind::Settings) {
            for (i, hint) in [
                (
                    fields.len() - 2,
                    self.tr("Поиск настроек", "Search settings"),
                ),
                (
                    fields.len() - 1,
                    self.tr("Команда или сочетание клавиш", "Command or key combination"),
                ),
                (11, "log, txt"),
                (12, "editor {file}"),
                (13, "tunnel_…"),
                (14, "API Key"),
            ] {
                fields[i]
                    .1
                    .update(cx, |field, cx| field.set_placeholder(hint, w, cx))
            }
        }
        if matches!(kind, Kind::Quick) {
            fields[0].1.update(cx, |f, cx| {
                f.set_placeholder(
                    self.tr(
                        "user@host:port или имя сервера",
                        "user@host:port or server name",
                    ),
                    w,
                    cx,
                )
            })
        }
        let mut forwards = Vec::new();
        if let Kind::Edit(s) = &kind {
            forwards = s
                .forwards
                .iter()
                .map(|f| server_form::Forward::new(Some(f), w, cx))
                .collect();
            let id = s.id.clone();
            let core = self.core.clone();
            let guard = fields[0].1.clone();
            let metadata = self.runtime.spawn_blocking(move || {
                use nexssh_core::secrets::Secrets;
                let saved = [
                    Secrets::password_account(&id),
                    Secrets::jump_password_account(&id),
                ]
                .map(|a| !id.is_empty() && core.secrets.has(&a));
                (saved, nexssh_core::keys::list_local_keys())
            });
            cx.spawn_in(w, async move |view, cx| {
                if let Ok((saved, keys)) = metadata.await {
                    let _ = view.update_in(cx, |v, w, cx| {
                        let Some(m) = v
                            .modal
                            .as_mut()
                            .filter(|m| m.fields.first().is_some_and(|f| f.1 == guard))
                        else {
                            return;
                        };
                        m.keys = keys;
                        m.has_secret = saved;
                        for (i, prefix) in ["password", "jumpPassword"].iter().enumerate() {
                            let key = format!(
                                "editor.{prefix}{}",
                                if saved[i] { "Saved" } else { "Empty" }
                            );
                            let hint = i18n::tr(&key, if v.english { "en" } else { "ru" });
                            m.fields[12 + i]
                                .1
                                .update(cx, |f, cx| f.set_placeholder(hint, w, cx))
                        }
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        let focus_index=match &kind {
            Kind::Extension(_,_,inputs)=>inputs.iter().position(|f|!f.2).unwrap_or(usize::MAX),
            _=>usize::from(edit || matches!(kind,Kind::Auth(_,Prompt::Sudo{..})))
        };
        if !matches!(kind, Kind::Settings)
            && let Some((_, f)) = fields.get(focus_index)
        {
            let f = if matches!(kind, Kind::Forward) {
                &fields[2].1
            } else {
                f
            };
            f.update(cx, |i, cx| {
                if matches!(kind, Kind::Search) {
                    i.set_placeholder(self.tr("Найти", "Find"), w, cx);
                }
                i.focus(w, cx)
            })
        } else {
            w.focus(&self.focus)
        }
        let remember = matches!(kind, Kind::Quit) && self.options.text("restoreTabs") != "never";
        self.modal = Some(Modal {
            profiles:match &kind {Kind::Edit(s) if !s.id.is_empty()=>self.profile_bindings(&s.id),_=>Default::default()},
            native_view:false,
            remote_qr: false,
            kind,
            title: title.into(),
            body,
            fields,
            error: String::new(),
            remember,
            grant_all: false,
            ai_find: false,
            remember_close: false,
            anchor: None,
            can_remember,
            search_flags: [false; 3],
            secrets,
            s3_reuse: false,
            page: 0,
            scroll: ScrollHandle::new(),
            connect_after: false,
            focused: edit.then_some(1),
            pick: None,
            association: "system".into(),
            notification_scope: String::new(),
            return_modal: None,
            agent_section: 0,
            agent_client: 0,
            agent_token: None,
            forwards,
            forget: [false; 2],
            has_secret: [false; 2],
            keys: Vec::new(),
        });
        if let Some(m) = self.modal.as_mut()
            && let Kind::S3(s3::Page::Form) = m.kind
        {
            let p = &self.s3.profile;
            m.search_flags = [p.virtual_host, p.public, p.readonly];
            m.remember = p.http;
            m.page = usize::from(
                p.virtual_host || p.public || p.readonly || p.http || !p.prefix.is_empty(),
            );
        }
        if matches!(self.modal.as_ref().map(|m| &m.kind), Some(Kind::Search)) {
            self.search(0, cx);
        }
        cx.notify()
    }
    pub(super) fn exercise_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke);
        let mut server = self.servers.servers[0].clone();
        server.auth = AuthKind::Password;
        self.dialog(Kind::Edit(Box::new(server)), w, cx);
        let m = self.modal.as_mut().unwrap();
        m.page = 4;
        for (i, text) in [
            (2, "65536"),
            (6, "user@jump.test:2200"),
            (11, "cd /tmp\npwd"),
            (12, "smoke-secret"),
            (13, "jump-secret"),
        ] {
            m.fields[i]
                .1
                .update(cx, |field, cx| field.set_value(text, w, cx))
        }
        let forward = server_form::Forward::new(
            Some(&ForwardSpec {
                kind: ForwardKind::Dynamic,
                bind_host: "127.0.0.1".into(),
                bind_port: 1080,
                target_host: String::new(),
                target_port: 0,
            }),
            w,
            cx,
        );
        m.forwards.push(forward);
        let id = self.servers.servers[0].id.clone();
        let original = m.fields[6].1.clone();
        self.activity_settings(&id, w, cx);
        let prefs = self.modal.as_ref().unwrap();
        assert!(matches!(prefs.kind, Kind::Settings));
        assert_eq!(prefs.page, panels::NOTIFICATIONS);
        assert_eq!(prefs.notification_scope, id);
        self.dismiss(w, cx);
        let editor = self.modal.as_ref().unwrap();
        assert_eq!(editor.page, 4);
        assert!(editor.fields[6].1 == original);
        assert_eq!(
            editor.fields[6].1.read(cx).value().as_str(),
            "user@jump.test:2200"
        );
    }
    pub(super) fn s3_keys_ready(&self, cx: &App) -> bool {
        assert!(self.smoke);
        let m = self.modal.as_ref().unwrap();
        let val = |i: usize| m.fields[i].1.read(cx).value();
        val(1).is_empty()
            && val(3).as_str() == "https://s3.ru-6.storage.selcloud.ru"
            && val(4).as_str() == "fixture-access"
            && val(5).as_str() == "fixture-secret"
            && val(6).as_str() == "fixture-token"
            && !m.s3_reuse
            && self.held_secret.is_none()
    }
    pub(super) fn verify_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke);
        self.submit(w, cx);
        let m = self.modal.as_mut().expect("bad port rejected");
        assert_eq!(m.page, 0);
        assert!(!m.error.is_empty());
        m.fields[2]
            .1
            .update(cx, |field, cx| field.set_value("2222", w, cx));
        self.submit(w, cx);
        assert!(self.modal.is_none());
        assert_eq!(self.servers.servers.len(), 1);
        let saved = &self.servers.servers[0];
        assert_eq!(saved.startup_commands.as_deref(), Some("cd /tmp\npwd"));
        assert_eq!(saved.port, 2222);
        assert_eq!(saved.jump_user.as_deref(), Some("user"));
        assert_eq!(saved.forwards[0].kind, ForwardKind::Dynamic);
        assert!(
            self.core
                .secrets
                .has(&nexssh_core::secrets::Secrets::password_account(&saved.id))
        );
    }
    fn search(&mut self, direction: i32, cx: &mut Context<Self>) {
        let Some(m) = self.modal.as_mut() else { return };
        if m.ai_find {
            let query = m.fields[0].1.read(cx).value().to_string();
            let flags = m.search_flags;
            self.find_ai(&query, flags, direction, cx);
            return;
        }
        let Some(tab) = self.tabs.iter().find(|t| Some(t.id) == self.active) else {
            return;
        };
        let mut t = tab.term.lock().unwrap();
        let [case, word, regex] = m.search_flags;
        t.find(
            &m.fields[0].1.read(cx).value(),
            case,
            word,
            regex,
            direction,
        );
        cx.notify()
    }
    pub fn submit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.submit_extension_form(w,cx) {return;}
        self.hide_secret(w, cx);
        if let Some(Kind::S3(page)) = self.modal.as_ref().map(|m| &m.kind) {
            return self.s3_submit(page.clone(), w, cx);
        }
        if self
            .modal
            .as_ref()
            .is_some_and(|m| matches!(m.kind, Kind::Search))
        {
            self.search(1, cx);
            return;
        }
        let Some(mut m) = self.modal.take() else {
            return;
        };
        if let Kind::Edit(s) = &m.kind {
            match server_form::commit(
                &self.core,
                &m,
                s,
                if self.english { "en" } else { "ru" },
                cx,
            ) {
                Ok((saved, warning, access_changed)) => {
                    self.set_marker("server", &saved.id);
                    self.options.value["agentProfiles"][&saved.id]=serde_json::json!(&m.profiles);
                    self.options.value["connectionRules"]["agentStartup"][&saved.id] =
                        self.links.allow_ai_start.into();
                    if self.links.editing.mode != 0 {
                        self.options.value["connectionRules"]["servers"][&saved.id] =
                            serde_json::json!(self.links.editing);
                    } else if let Some(obj) =
                        self.options.value["connectionRules"]["servers"].as_object_mut()
                    {
                        obj.remove(&saved.id);
                    }
                    self.save();
                    if access_changed {
                        self.integration.controller.forget_server(&saved.id);
                        self.core.sessions.revoke_server_sudo(Some(&saved.id));
                    } else {
                        self.integration
                            .controller
                            .forget_interactive_server(&saved.id);
                        self.core.sessions.forget_server_shells(&saved.id);
                    }
                    self.servers = self.core.store.snapshot();
                    self.publish_profiles();
                    // Apply just the monitoring policy to live tabs, without rebinding a
                    // connection to any other edited address, credential or port.
                    let mut refresh = false;
                    for tab in &mut self.tabs {
                        if let Some(profile) = tab.server.as_mut()
                            && profile.id == saved.id
                            && (profile.resource_monitoring != saved.resource_monitoring
                                || profile.agent_interactive_ssh != saved.agent_interactive_ssh)
                        {
                            profile.resource_monitoring = saved.resource_monitoring;
                            profile.agent_interactive_ssh = saved.agent_interactive_ssh;
                            self.metrics.retain(|id| id != tab.id);
                            refresh |= self.active == Some(tab.id);
                        }
                    }
                    if refresh || self.active.is_none() {
                        self.monitor_active();
                    }
                    if m.connect_after {
                        self.connect(Some(saved), None, w, cx)
                    }
                    if let Some(message) = warning {
                        self.notice = message
                    }
                    w.focus(&self.focus);
                    self.next_prompt(w, cx)
                }
                Err((page, message)) => {
                    m.page = page;
                    m.scroll = ScrollHandle::new();
                    m.error = message;
                    m.pick = None;
                    w.focus(&self.focus);
                    self.modal = Some(m);
                }
            }
            cx.notify();
            return;
        }
        if matches!(m.kind, Kind::Load) {
            let file = m.fields[0].1.read(cx).value();
            let read = (|| -> anyhow::Result<_> {
                let bytes = std::fs::read(file.as_str())?;
                Ok(nexssh_core::backup::parse(&bytes)?)
            })();
            match read {
                Ok(data) => self.dialog(Kind::Restore(Arc::new(data)), w, cx),
                Err(e) => {
                    self.modal = Some(Modal {
                        error: e.to_string(),
                        ..m
                    });
                    cx.notify()
                }
            }
            return;
        }
        let result = self.apply(&m, w, cx);
        match result {
            Ok(()) => {
                w.focus(&self.focus);
                self.next_prompt(w, cx)
            }
            Err(e) => {
                self.modal = Some(Modal {
                    error: e.to_string(),
                    ..m
                })
            }
        }
        cx.notify()
    }
    fn apply(&mut self, m: &Modal, w: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        if let Kind::RemoteEdit(req) = &m.kind {
            let password = m
                .fields
                .first()
                .map(|(_, i)| i.read(cx).value().to_string());
            return self.confirm_edit(req, password);
        }
        let values: Vec<_> = m
            .fields
            .iter()
            .map(|(_, i)| i.read(cx).value().to_string())
            .collect();
        let val = |i: usize| values[i].trim().to_owned();

        let remember = m.remember && m.can_remember;
        match &m.kind {
            Kind::Extension(..)=>{},
            Kind::Quick => {
                let q = val(0);
                let server = match self
                    .quick_matches(&q)
                    .get(m.page.wrapping_sub(usize::from(!q.is_empty())))
                {
                    Some(panels::QuickRow::Bucket(p)) => {
                        self.open_bucket((*p).clone(), m.connect_after, w, cx);
                        return Ok(());
                    }
                    Some(panels::QuickRow::Server(s)) => Some((*s).clone()),
                    _ => None,
                };
                if !m.connect_after
                    && let Some(server) = &server
                    && let Some(tab) = self
                        .tabs
                        .iter()
                        .find(|t| t.server.as_ref().is_some_and(|s| s.id == server.id))
                {
                    self.select(Some(tab.id), w, cx);
                    return Ok(());
                }
                let s = match server {
                    Some(s) => s,
                    None => Destination::parse(&q)?.to_server(),
                };
                self.connect(Some(s), None, w, cx)
            }
            Kind::Permission(req) => self.integration.controller.answer_scoped(
                req.id,
                true,
                remember,
                m.grant_all && m.can_remember,
            ),
            Kind::RenewToken | Kind::RemoveTunnel | Kind::ForgetTunnel => {
                match m.kind {
                    Kind::RenewToken => self.agent_token(true, w, cx),
                    Kind::RemoveTunnel => {
                        self.integration.tunnel.send(secure_tunnel::Action::Remove)
                    }
                    _ => self.integration.tunnel.send(secure_tunnel::Action::Forget),
                }
                self.dialog(Kind::Settings, w, cx);
                self.modal.as_mut().unwrap().page = 5;
            }
            Kind::Edit(_) => unreachable!(),
            Kind::Delete(id) => {
                self.core.delete_server(id)?;
                if let Some(map)=self.options.value["agentProfiles"].as_object_mut(){map.remove(id);}
                self.save();
                self.publish_profiles();
                self.integration.controller.forget_server(id);
                self.core.sessions.revoke_server_sudo(Some(id));
                self.servers = self.core.store.snapshot();
            }
            Kind::Auth(id, prompt) => {
                let reply = match prompt {
                    Prompt::HostKey {
                        check: HostKeyStatus::Revoked,
                        ..
                    } => PromptReply::Cancel,
                    Prompt::Sudo { .. } => PromptReply::Sudo {
                        command: val(0),
                        password: nexssh_core::exec::SudoPassword::new(values[1].clone()),
                        until_disconnect: remember || m.grant_all,
                        all: m.grant_all && m.can_remember,
                    },
                    Prompt::HostKey { .. } => PromptReply::HostKey {
                        accept: true,
                        remember,
                    },
                    Prompt::User { .. } => PromptReply::User { name: val(0) },
                    Prompt::Password { .. } | Prompt::Passphrase { .. } => PromptReply::Secret {
                        value: values[0].clone(),
                        remember,
                    },
                    Prompt::KeyboardInteractive { .. } => PromptReply::Answers { values },
                };
                self.core.sessions.answer(*id, reply)?;
                self.pending.retain(|p| p.1 != *id);
            }
            Kind::Paste(id, text) => {
                if let Some(t) = self.tabs.iter().find(|t| t.id == *id) {
                    let data = t.term.lock().unwrap().paste(text);
                    self.send(*id, data, cx)
                }
            }
            Kind::InstallUpdate => {
                self.updater
                    .install()
                    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                self.snapshot_tabs(false);
                self.core.sessions.close_all();
                w.remove_window();
            }
            Kind::Search | Kind::WhatsNew(_) => {}
            Kind::Forward => {
                let mut values = values;
                values[0] = ["L", "R", "D"][m.page].into();
                if m.page == 2 {
                    values[3].clear();
                    values[4].clear();
                }
                let spec = panels::forward_spec(&values)?;
                if let Some(id) = self.active {
                    let core = self.core.clone();
                    let tx = self.tx.clone();
                    self.runtime.spawn(async move {
                        let result = core.sessions.add_forward(id, spec).await;
                        let _ = tx.try_send(Message::Notice(
                            result
                                .map(|_| ui("gpui.forwarded").into())
                                .unwrap_or_else(|e| e.to_string()),
                        ));
                    });
                }
            }
            Kind::CloneGroup(from, members) => {
                self.core.store.duplicate_group(from, &val(0), *members)?;
                self.options.value["markers"]["group"][val(0)] =
                    self.options.value["markers"]["group"][from].clone();
                self.save();
                self.servers = self.core.store.snapshot();
            }
            Kind::Group(from) => {
                anyhow::ensure!(!val(0).is_empty(), ui("gpui.enterName"));
                if from.is_empty() {
                    let mut names = self.servers.groups.clone();
                    names.push(val(0));
                    self.core.store.set_groups(names)?
                } else {
                    if from != &val(0) {
                        self.core.store.rename_group(from, &val(0))?;
                        self.move_buckets(from, &val(0))?;
                        if let Some(groups) = self.options.value["markers"]["group"].as_object_mut()
                        {
                            groups.remove(from);
                        }
                    }
                }
                self.set_marker("group", &val(0));
                self.save();
                self.servers = self.core.store.snapshot();
            }
            Kind::Ungroup(group) => {
                self.core.store.remove_group(group)?;
                self.move_buckets(group, "")?;
                if let Some(groups) = self.options.value["markers"]["group"].as_object_mut() {
                    groups.remove(group);
                }
                self.save();
                self.servers = self.core.store.snapshot();
            }
            Kind::History => {
                if let Some(tab) = self.current() {
                    let text = tab.term.lock().unwrap().history(self.scrollback + 1000);
                    write_new(&PathBuf::from(val(0)), text.as_bytes())?;
                    self.notice = ui("gpui.savedHistory").into();
                }
            }
            Kind::RestoreTabs => self.restore_tabs(w, cx),
            Kind::Quit => {
                if m.remember_close {
                    self.options.value["closeAction"] = "quit".into();
                }
                self.save_session_list(m.remember);
                self.core.sessions.close_all();
                w.remove_window();
            }
            Kind::FileMenu(_)
            | Kind::Tabs
            | Kind::ServerTabs(_)
            | Kind::TabOptions(_)
            | Kind::Session
            | Kind::Load => {}
            Kind::Backup => {
                let path = PathBuf::from(val(0));
                anyhow::ensure!(!path.as_os_str().is_empty(), ui("gpui.enterFile"));
                let core = self.core.clone();
                let tx = self.tx.clone();
                let prefs = self.options.value.clone();
                self.runtime.spawn_blocking(move || {
                    let result = (|| -> anyhow::Result<String> {
                        let data = nexssh_core::backup::create(
                            &core,
                            prefs,
                            (!values[1].is_empty()).then_some(values[1].as_str()),
                        )?;
                        write_new(&path, &data.json)?;
                        Ok(ui("gpui.savedBackup")
                            .replace("{passwords}", &data.passwords.to_string()))
                    })();
                    let _ = tx.try_send(Message::Notice(result.unwrap_or_else(|e| e.to_string())));
                });
            }
            Kind::Restore(data) => {
                anyhow::ensure!(
                    values.last().is_some_and(|s| s == ui("gpui.yes")),
                    ui("gpui.confirmRequired")
                );
                anyhow::ensure!(self.tabs.is_empty(), ui("gpui.closeFirst"));
                let passwords = data.open_passwords(&values[0])?;
                let result = nexssh_core::backup::restore(&self.core, data, &passwords);
                self.servers = self.core.store.snapshot();
                let r = result?;
                self.restore_options(data.settings.clone(), w, cx);
                self.notice = ui("gpui.restored")
                    .replace("{servers}", &r.servers.to_string())
                    .replace("{passwords}", &r.passwords.to_string())
                    .replace("{errors}", &r.passwords_failed.to_string());
            }
            Kind::S3(_)
            | Kind::Activity
            | Kind::Settings
            | Kind::NewTab
            | Kind::Shell
            | Kind::Log => {}
            kind => {
                let dir = self
                    .files
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!(ui("gpui.closedFiles")))?
                    .path
                    .clone();
                if matches!(kind, Kind::Folder | Kind::Rename(_)) {
                    anyhow::ensure!(
                        !matches!(val(0).as_str(), "" | "." | "..")
                            && !val(0).contains(['/', '\\']),
                        ui("gpui.invalidName")
                    )
                }
                if matches!(kind, Kind::Download(_) | Kind::Upload) {
                    anyhow::ensure!(!val(0).is_empty(), ui("gpui.enterPath"))
                }
                self.list_files(
                    dir,
                    Some((kind.clone(), values.first().cloned().unwrap_or_default())),
                );
            }
        }
        Ok(())
    }
    pub(crate) fn list_files(&mut self, path: String, action: Option<(Kind, String)>) {
        self.request_files(path, action, None);
    }
    pub(crate) fn request_files(
        &mut self,
        path: String,
        action: Option<(Kind, String)>,
        dropped: Option<(String, Vec<PathBuf>)>,
    ) {
        let Some(id) = self.active else { return };
        self.file_request += 1;
        let seq = self.file_request;
        let f = self.files.get_or_insert_with(|| Files {
            selected: None,
            scroll: ScrollHandle::new(),
            menu_y: 0.,
            path: ".".into(),
            entries: vec![],
            last_error: None,
            busy: false,
        });
        f.busy = true;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.runtime.spawn(async move {
            let result = async {
                let ssh = core.sessions.sftp(id).await?;
                let path = ssh.resolve(&path).await?;
                if let Some((destination, paths)) = dropped {
                    let result = super::files::upload_dropped(&ssh, &destination, paths).await;
                    let notice = match result {
                        Ok(n) if n > 0 => format!("SFTP · {n} ✓"),
                        Ok(_) => String::new(),
                        Err(e) => e.to_string(),
                    };
                    let _ = tx.try_send(Message::Notice(notice));
                }
                if let Some((action, value)) = action {
                    let cancel = std::sync::atomic::AtomicBool::new(false);
                    match action {
                        Kind::Mode(file) => {
                            let mode = u32::from_str_radix(value.trim(), 8)?;
                            anyhow::ensure!(mode <= 0o7777, ui("gpui.invalidMode"));
                            ssh.chmod(&file, mode, false).await?;
                        }
                        Kind::Folder => ssh.mkdir(&sftp::join(&path, &value)).await?,
                        Kind::Download(file) => {
                            let dest = ssh
                                .download(&file, &PathBuf::from(value), &mut |_| {}, &cancel)
                                .await?;
                            let _ = tx.try_send(Message::Notice(dest.display().to_string()));
                        }
                        Kind::Upload => {
                            let file = PathBuf::from(value);
                            let name = file
                                .file_name()
                                .and_then(|n| n.to_str())
                                .ok_or_else(|| anyhow::anyhow!(ui("gpui.invalidName")))?;
                            let dest = sftp::join(&path, name);
                            if super::files::upload_dropped(&ssh, &path, vec![file]).await? > 0 {
                                let _ = tx.try_send(Message::Notice(dest));
                            }
                        }
                        Kind::Rename(file) => ssh.rename(&file, &sftp::join(&path, &value)).await?,
                        Kind::Remove(file) => ssh.remove(&file).await?,
                        _ => {}
                    }
                }
                let entries = ssh.list(&path).await?;
                Ok((path, entries))
            }
            .await;
            let _ = tx.try_send(Message::Files(id, seq, result));
        });
    }
}
impl Client {
    pub(crate) fn overlay(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        match &m.kind {
            Kind::S3(page) => return self.bucket_panel(m, page, cx),
            Kind::Search => return self.find_bar(m, cx),
            Kind::Forward => return self.forward_panel(m, cx),
            Kind::TabOptions(id) => return self.tab_options(*id, m, cx),
            Kind::Session => return self.session_menu(m, cx),
            Kind::ServerTabs(server) => return self.server_tab_menu(server, m, cx),
            Kind::Quit => return self.quit_menu(m, cx),
            Kind::Activity => return self.activity_view(cx),
            Kind::Settings => return self.preferences(m, cx),
            Kind::Edit(s) => return self.editor(m, s, cx),
            Kind::Quick => return self.quick(m, cx),
            Kind::FileMenu(file) => return self.file_menu(file, cx),
            Kind::Shell | Kind::NewTab => return self.launch_menu(m, cx),
            _ => {}
        }
        let mut content = div()
            .id("dialog-scroll")
            .overflow_y_scroll()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2();
        if !m.body.is_empty() {
            content = content.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(13.))
                    .child(m.body.clone()),
            )
        }
        for (i, (label, f)) in m.fields.iter().enumerate() {
            if m.secrets.contains_key(&i) {
                content = content.child(self.secret_field(m, i, label, false, cx));
                continue;
            }
            if matches!(m.kind, Kind::Log) {
                content = content.child(
                    div()
                        .w_full()
                        .h(px(255.))
                        .flex_shrink_0()
                        .child(Input::new(f).disabled(true).h_full()),
                );
                continue;
            }
            content = content.child(
                row()
                    .flex_shrink_0()
                    .gap_2()
                    .child(
                        div()
                            .w(px(150.))
                            .text_color(self.c("text-2"))
                            .child(label.clone()),
                    )
                    .child(div().flex_1().min_w_0().child(Input::new(f))),
            );
        }
        if m.can_remember {
            let label = match &m.kind {
                Kind::Auth(_, Prompt::Sudo { .. }) => self.tr(
                    "Разрешать этому агенту до отключения SSH",
                    "Allow this agent until SSH disconnects",
                ),
                Kind::Permission(_) => self.tr(
                    "Разрешать этому агенту до закрытия вкладки",
                    "Allow this agent until the tab closes",
                ),
                _ => self.tr("Запомнить", "Remember"),
            };
            content = content.child(
                row()
                    .id("remember")
                    .py_1()
                    .gap_2()
                    .cursor_pointer()
                    .child(
                        row()
                            .size(px(16.))
                            .flex_shrink_0()
                            .justify_center()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(self.c(if m.remember { "primary" } else { "text-2" }))
                            .when(m.remember, |b| {
                                b.bg(self.c("primary")).child(
                                    icon("check")
                                        .size(px(13.))
                                        .text_color(self.c("primary-text")),
                                )
                            }),
                    )
                    .child(label)
                    .on_click(cx.listener(|v, _, _, cx| {
                        let m = v.modal.as_mut().unwrap();
                        m.remember = !m.remember;
                        m.grant_all = false;
                        cx.notify()
                    })),
            );
        }
        let ordinary = matches!(&m.kind,Kind::Permission(req) if matches!(req.tool.as_str(),"run_command"|"upload"|"write_file"));
        let pty = matches!(&m.kind,Kind::Permission(req) if req.tool==agents::INTERACTIVE_APPROVAL);
        if m.can_remember
            && (ordinary || pty || matches!(&m.kind, Kind::Auth(_, Prompt::Sudo { .. })))
        {
            if ordinary || pty {
                let info = if ordinary {
                    self.tr(
                        "Команды и запись файлов по SFTP. Для sudo требуется отдельное разрешение.",
                        "Commands and SFTP writes. Sudo requires separate approval.",
                    )
                } else {
                    self.tr(
                        "Только интерактивные команды SSH.",
                        "Interactive SSH commands only.",
                    )
                };
                content = content.child(
                    div()
                        .pl(px(24.))
                        .text_xs()
                        .text_color(self.c("text-2"))
                        .child(info),
                );
            }
            content=content.child(row().id("grant-all").gap_2().py_1().cursor_pointer()
                .child(row().size(px(16.)).flex_shrink_0().justify_center().rounded(px(4.)).border_1().border_color(self.c("amber"))
                    .when(m.grant_all,|b|b.bg(self.c("amber")).child(icon("check").size(px(13.)).text_color(self.c("primary-text")))))
                .child(self.tr("Разрешить всё до отключения SSH","Allow all until SSH disconnects"))
                .on_click(cx.listener(|v,_,_,cx|{
                    if let Some(m) = v.modal.as_mut() {
                        m.grant_all = !m.grant_all;
                        m.remember = false;
                    }
                    cx.notify()
                })))
                .child(div().pl(px(24.)).text_xs().text_color(self.c(if m.grant_all{"amber"}else{"text-2"})).child(
                self.tr("Для этого агента в этой вкладке — команды, файлы, интерактивный SSH и sudo. Пароль при необходимости запросит NexSSH.","Commands, files, interactive SSH and sudo for this agent and tab. NexSSH may still ask for a password.")));
        }
        if matches!(m.kind, Kind::Tabs) {
            for t in &self.tabs {
                let id = t.id;
                content = content.child(
                    row()
                        .child(
                            self.btn(
                                format!("go{id}"),
                                if t.remote { "server" } else { "terminal" },
                                &t.title,
                                cx,
                                move |v, w, cx| {
                                    v.modal = None;
                                    v.select(Some(id), w, cx);
                                    v.next_prompt(w, cx)
                                },
                            )
                            .flex_1()
                            .min_w_0(),
                        )
                        .child(self.btn(format!("end{id}"), "x", "", cx, move |v, w, cx| {
                            v.close(id, w, cx)
                        })),
                );
            }
        }
        if matches!(m.kind, Kind::Log) {
            content = content.child(self.btn(
                "history",
                "download",
                ui("gpui.saveHistory"),
                cx,
                |v, w, cx| v.dialog(Kind::History, w, cx),
            ))
        }
        let mut footer = row().justify_end().gap_2();
        if matches!(m.kind, Kind::WhatsNew(_)) {
            footer = footer.child(self.btn(
                "release-notes",
                "",
                self.tr("Все изменения", "Full release notes"),
                cx,
                |_, _, cx| {
                    cx.open_url(concat!(
                        "https://github.com/likDanil/NexSSH/releases/tag/v",
                        env!("CARGO_PKG_VERSION")
                    ))
                },
            ));
        }
        if matches!(&m.kind, Kind::Group(_)) {
            content = content.child(self.marker_palette(false, cx));
        }
        if let Kind::Group(name) = &m.kind
            && !name.is_empty()
        {
            let group = name.clone();
            content = content.child(self.btn(
                "group-add",
                "plus",
                self.tr("Добавить сервер", "Add server"),
                cx,
                move |v, w, cx| {
                    v.dialog(
                        Kind::Edit(Box::new(Server {
                            group: group.clone(),
                            ..Server::default()
                        })),
                        w,
                        cx,
                    );
                },
            ));
            for members in [false, true] {
                let from = name.clone();
                let label = if members {
                    self.tr("Дублировать с серверами", "Duplicate with servers")
                } else {
                    self.tr("Дублировать пустую группу", "Duplicate group only")
                };
                content = content.child(self.btn(
                    format!("clone-{members}"),
                    "duplicate",
                    label,
                    cx,
                    move |v, w, cx| v.dialog(Kind::CloneGroup(from.clone(), members), w, cx),
                ));
            }
            let group = name.clone();
            footer = footer
                .child(self.btn(
                    "ungroup",
                    "trash",
                    ui("gpui.remove"),
                    cx,
                    move |v, w, cx| v.dialog(Kind::Ungroup(group.clone()), w, cx),
                ))
                .child(div().flex_1());
        }
        if let Some(time) = self.countdown(m) {
            footer = footer
                .child(div().flex_1().text_color(self.c("amber")).child(time))
                .child(self.btn(
                    "later",
                    "",
                    self.tr("Позже", "Later"),
                    cx,
                    |v, w, cx| v.defer_request(w, cx),
                ));
        }
        footer = footer.child(self.btn(
            "cancel",
            "",
            if matches!(m.kind, Kind::Permission(_)) {
                self.tr("Запретить", "Deny")
            } else if matches!(m.kind, Kind::WhatsNew(_)) {
                self.tr("Закрыть", "Close")
            } else if m.button().is_empty() {
                ui("window.close")
            } else {
                ui("common.cancel")
            },
            cx,
            |v, w, cx| v.dismiss(w, cx),
        ));
        if !m.button().is_empty() {
            footer = footer.child(
                self.btn(
                    "submit",
                    "",
                    if matches!(
                        m.kind,
                        Kind::Permission(_) | Kind::Auth(_, Prompt::Sudo { .. })
                    ) {
                        if m.grant_all {
                            self.tr("Разрешить всё", "Allow all")
                        } else if !m.remember {
                            self.tr("Разрешить один раз", "Allow once")
                        } else if matches!(m.kind, Kind::Permission(_)) {
                            self.tr("До закрытия вкладки", "Until tab closes")
                        } else {
                            self.tr("До отключения SSH", "Until disconnect")
                        }
                    } else {
                        m.button()
                    },
                    cx,
                    |v, w, cx| v.submit(w, cx),
                )
                .bg(self.c("primary"))
                .text_color(self.c("primary-text")),
            )
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000088))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(510.))
                    .max_h(relative(0.9))
                    .gap_4()
                    .p_5()
                    .rounded_xl()
                    .shadow_lg()
                    .border_1()
                    .border_color(self.c("border"))
                    .bg(self.c("elevated"))
                    .when_some(self.protected_frame(m),|d,style|{
                        let border=Rgba::try_from(style.border.as_str()).unwrap_or_else(|_|self.c("border"));
                        d.rounded(px(style.radius.min(32) as f32)).border_color(border)
                            .when(style.width>0,|d|d.w(px(style.width.clamp(460,760) as f32)).max_w(relative(0.95)))
                    })
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(m.title.clone()),
                    )
                    .child(content)
                    .when(!m.error.is_empty(), |d| {
                        d.child(div().text_color(self.c("red")).child(m.error.clone()))
                    })
                    .child(footer),
            )
    }
}

fn write_new(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new(".")),
    )?;
    file.write_all(bytes)?;
    file.persist_noclobber(path)?;
    Ok(())
}
