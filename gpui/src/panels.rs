#[path = "agent_settings.rs"]
mod agent_settings;
#[path = "extension_settings.rs"]
mod extension_settings;
pub(crate) use extension_settings::ExtensionList;
#[path = "file_settings.rs"]
mod file_settings;
use super::*;
use crate::i18n::ui;
use gpui_component::{
    Sizable,
    scroll::{Scrollbar, ScrollbarShow},
};
use layout::icon;
use nexssh_core::AgentAccess;

pub(crate) const NOTIFICATIONS: usize = 6;
pub(crate) const ABOUT: usize = 8;
const CONNECTIONS: usize = 9;
pub(crate) const SETTINGS_PAGES: usize = preferences::catalog::SECTIONS.len() + 4;
const EXTENSIONS: usize = 11;
const REMOTE: usize = 10;
impl Client {
    pub(super) fn backdrop(&self, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000080))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(self.viewport_height * 0.11))
            .child(div().absolute().inset_0().on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, w, cx| v.dismiss(w, cx)),
            ))
    }
    pub(super) fn panel(&self, width: f32) -> Div {
        div()
            .occlude()
            .w(px(width))
            .max_w(relative(0.95))
            .max_h(relative(0.99))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(self.c("bg"))
            .border_1()
            .border_color(self.c("border"))
            .shadow_lg()
    }
    pub(super) fn segment(
        &self,
        id: &str,
        label: &str,
        active: bool,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        self.btn(id.to_owned(), "", label, cx, act)
            .h(px(26.))
            .px(px(8.))
            .text_color(self.c(if active { "text" } else { "text-2" }))
            .rounded(px(5.))
            .when(active, |r| r.bg(self.c("surface")))
    }
    fn pages(&self, m: &Modal, labels: &[&str], cx: &mut Context<Self>) -> Div {
        let mut tabs = row()
            .flex_shrink_0()
            .bg(self.c("hover"))
            .rounded(px(7.))
            .h(px(30.))
            .p(px(2.));
        for (i, label) in labels.iter().enumerate() {
            tabs = tabs.child(
                self.segment(
                    &format!("page{i}"),
                    label,
                    m.page == i,
                    cx,
                    move |v, w, cx| {
                        if let Some(m) = v.modal.as_mut() {
                            m.page = i;
                            m.scroll = ScrollHandle::new();
                            m.pick = None;
                            m.error.clear();
                            if matches!(m.kind, Kind::Edit(_))
                                && let Some(index) =
                                    [Some(1), None, Some(6), None, Some(11), None][i]
                            {
                                m.fields[index].1.update(cx, |field, cx| field.focus(w, cx))
                            } else {
                                w.focus(&v.focus)
                            }
                        }
                    },
                )
                .min_w_0()
                .flex_shrink()
                .flex_grow()
                .justify_center(),
            )
        }
        tabs
    }
    pub(crate) fn settings_stack(&self) -> Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(20.))
    }

    pub(crate) fn settings_heading(&self, label: &str) -> Div {
        row().gap(px(9.)).mb(px(10.)).child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label.to_owned()),
        )
    }

    pub(crate) fn settings_group(&self, label: &str, card: Div) -> Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .when(!label.is_empty(), |d| d.child(self.settings_heading(label)))
            .child(card)
    }

    pub(crate) fn settings_intro(
        &self,
        symbol: &str,
        label: &str,
        detail: &str,
        control: impl IntoElement,
    ) -> Div {
        let color = self.c("green");
        let compact = self.viewport_width < 950.;
        let title = row()
            .gap(px(12.))
            .child(
                row()
                    .size(px(36.))
                    .flex_shrink_0()
                    .justify_center()
                    .rounded(px(10.))
                    .bg(Hsla::from(color).opacity(0.12))
                    .child(icon(symbol).size(px(19.)).text_color(color)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label.to_owned()),
                    )
                    .when(!detail.is_empty(), |b| {
                        b.child(
                            div()
                                .max_w(px(360.))
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(self.c("text-2"))
                                .child(detail.to_owned()),
                        )
                    }),
            );
        row()
            .gap(px(12.))
            .py(px(14.))
            .flex_shrink_0()
            .when(compact, |b| b.flex_col().items_start())
            .child(
                title
                    .when(!compact, |b| b.flex_1().min_w_0())
                    .when(compact, |b| b.w_full()),
            )
            .child(control)
    }

    pub(crate) fn settings_card(&self) -> Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .px(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(self.c("border"))
            .bg(self.c("surface"))
    }

    pub(crate) fn setting(&self, label: &str, detail: &str, control: impl IntoElement) -> Div {
        let prefs = self
            .modal
            .as_ref()
            .is_some_and(|m| matches!(m.kind, Kind::Settings | Kind::Activity));
        row()
            .w_full()
            .py(px(6.))
            .when(!detail.is_empty(), |r| r.py(px(8.)))
            .min_h(px(44.))
            .when(prefs, |r| r.min_h(px(54.)).py(px(11.)).text_size(px(14.)))
            .line_height(px(17.))
            .flex_shrink_0()
            .gap(px(16.))
            .border_b_1()
            .border_color(self.c("border-soft"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .when(prefs, |r| r.gap(px(4.)))
                    .child(
                        div()
                            .when(prefs, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(label.to_owned()),
                    )
                    .when(!detail.is_empty(), |r| {
                        r.child(
                            div()
                                .max_w(px(
                                    if self
                                        .modal
                                        .as_ref()
                                        .is_some_and(|m| matches!(m.kind, Kind::Edit(_)))
                                    {
                                        260.
                                    } else {
                                        380.
                                    },
                                ))
                                .text_size(px(if prefs { 12.5 } else { 11.5 }))
                                .line_height(px(if prefs { 18. } else { 16. }))
                                .text_color(self.c("text-2"))
                                .child(detail.to_owned()),
                        )
                    }),
            )
            .when(!prefs && !detail.is_empty(), |r| r.items_start())
            .when(
                prefs && self.viewport_width < 820. && !detail.is_empty(),
                |r| r.flex_col().items_start().gap(px(8.)),
            )
            .child(control)
    }
    pub(crate) fn switch(
        &self,
        id: impl Into<SharedString>,
        checked: bool,
        cx: &mut Context<Self>,
        toggle: impl Fn(&mut Self) + 'static,
    ) -> Stateful<Div> {
        row()
            .id(id.into())
            .w(px(34.))
            .h(px(20.))
            .rounded_full()
            .p(px(2.))
            .cursor_pointer()
            .bg(self.c(if checked { "green" } else { "active" }))
            .when(checked, |r| r.justify_end())
            .child(div().size(px(16.)).rounded_full().bg(self.c("frame")))
            .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                toggle(v);
                cx.notify()
            }))
    }
    fn browse_field(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some((_, input)) = self
            .modal
            .as_ref()
            .and_then(|m| m.fields.get(index))
            .cloned()
        else {
            return;
        };
        let future = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(w, async move |view, cx| {
            if let Ok(Ok(Some(paths))) = future.await
                && let Some(path) = paths.first()
            {
                let _ = view.update_in(cx, |v, w, cx| {
                    if v.modal
                        .as_ref()
                        .is_none_or(|m| m.fields.get(index).is_none_or(|f| f.1 != input))
                    {
                        return;
                    }
                    let mut value = path.display().to_string();
                    if index < 2 && value.contains(' ') {
                        value = format!("\"{value}\"")
                    }
                    input.update(cx, |f, cx| f.set_value(value.clone(), w, cx));
                    if index < 2 {
                        v.patch(["localShellCommand", "editorCommand"][index], &value)
                    }
                    cx.notify()
                });
            }
        })
        .detach()
    }
    fn pick_backup(&mut self, export: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.modal.as_ref() else { return };
        let guard = m.fields[0].1.clone();
        let password = if export && m.remember {
            let value = m.fields[9].1.read(cx).value();
            if value.is_empty() || value != m.fields[10].1.read(cx).value() {
                return;
            }
            value.to_string()
        } else {
            String::new()
        };
        let save =
            export.then(|| cx.prompt_for_new_path(&sftp::download_dir(), Some("NexSSH.json")));
        let load = (!export).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            })
        });
        cx.spawn_in(w, async move |view, cx| {
            let path = if let Some(save) = save {
                save.await.ok().and_then(Result::ok).flatten()
            } else {
                load.unwrap()
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|p| p.into_iter().next())
            };
            if let Some(path) = path {
                let _ = view.update_in(cx, |v, w, cx| {
                    if v.modal
                        .as_ref()
                        .is_none_or(|m| m.fields.first().is_none_or(|f| f.1 != guard))
                    {
                        return;
                    }
                    v.dialog(if export { Kind::Backup } else { Kind::Load }, w, cx);
                    let m = v.modal.as_ref().unwrap();
                    m.fields[0]
                        .1
                        .update(cx, |f, cx| f.set_value(path.display().to_string(), w, cx));
                    if export {
                        m.fields[1]
                            .1
                            .update(cx, |f, cx| f.set_value(password, w, cx))
                    }
                    v.submit(w, cx)
                });
            }
        })
        .detach()
    }
    fn export_log(&self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = logger::dir() else { return };
        let picker = cx.prompt_for_new_path(&sftp::download_dir(), Some("nexssh.log"));
        let tx = self.tx.clone();
        let runtime = self.runtime.handle().clone();
        cx.spawn_in(w, async move |_, _| {
            if let Ok(Ok(Some(path))) = picker.await {
                runtime.spawn_blocking(move || {
                    let result = (|| -> anyhow::Result<String> {
                        let text = format!(
                            "NexSSH {} · {} {}\n{}",
                            env!("CARGO_PKG_VERSION"),
                            std::env::consts::OS,
                            std::env::consts::ARCH,
                            logger::read(&dir)?
                        );
                        write_new(&path, text.as_bytes())?;
                        Ok(path.display().to_string())
                    })();
                    let _ = tx.try_send(Message::Notice(result.unwrap_or_else(|e| e.to_string())));
                });
            }
        })
        .detach()
    }
    fn preference_choices(
        &self,
        r: &preferences::catalog::SettingRow,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut bar = row()
            .w(px(if self.viewport_width < 820. {
                268.
            } else {
                284.
            }))
            .flex_shrink_0()
            .p(px(3.))
            .gap(px(2.))
            .rounded(px(9.))
            .bg(self.c("hover"));
        let enabled = r.enabled;
        for choice in &r.choices {
            if choice.value == "tray" && !self.tray_available {
                continue;
            }
            let key = r.key.clone();
            let value = choice.value.clone();
            let selected = value == r.value;
            let symbol = match (key.as_str(), value.as_str()) {
                ("filesDoubleClick", "download") => "download",
                ("filesDoubleClick", "edit") => "edit",
                ("filesSortDesc", "false") => "arrowUp",
                ("filesSortDesc", "true") => "arrowDown",
                _ => "",
            };
            bar = bar.child(
                self.btn(
                    format!("{key}-{value}"),
                    symbol,
                    &choice.label,
                    cx,
                    move |v, _, _| {
                        if enabled {
                            v.patch(&key, &value)
                        }
                    },
                )
                .h(px(28.))
                .gap(px(5.))
                .px(px(4.))
                .flex_grow()
                .flex_shrink()
                .justify_center()
                .text_size(px(13.))
                .text_color(self.c(if selected { "text" } else { "text-2" }))
                .when(selected, |b| {
                    b.bg(self.c("elevated")).font_weight(FontWeight::SEMIBOLD)
                }),
            );
        }
        bar
    }

    fn preference_group(&self, section: &str, key: &str) -> &'static str {
        match section {
            "general" => match key {
                "fontFamily" | "fontSize" | "lineHeight" => {
                    self.tr("Шрифт терминала", "Terminal font")
                }
                "sidebarAutoHide" | "statusBar" => self.tr("Рабочее пространство", "Workspace"),
                _ => self.tr("Запуск и закрытие", "Startup and closing"),
            },
            "interface" => self.tr("Навигация по серверам", "Server navigation"),
            "terminal" => match key {
                "cursorStyle" | "cursorBlink" | "scrollback" => {
                    self.tr("Курсор и история", "Cursor and history")
                }
                "copyOnSelect" | "rightClickPaste" | "pasteWarning" => {
                    self.tr("Буфер обмена", "Clipboard")
                }
                k if k.starts_with("highlight") => self.tr("Подсветка текста", "Text highlighting"),
                _ => self.tr("Локальный терминал", "Local terminal"),
            },
            "keyboard" => match key {
                "ctrlKInTerminal" => "",
                "shortcut.find" | "shortcut.copyPaste" | "shortcut.fontSize" => {
                    self.tr("Терминал", "Terminal")
                }
                "shortcut.sidebar"
                | "shortcut.fullscreen"
                | "shortcut.settings"
                | "shortcut.files" => self.tr("Интерфейс", "Interface"),
                _ => self.tr("Сеансы и вкладки", "Sessions and tabs"),
            },
            "about" => match key {
                "version" | "project-home" => "",
                "update-status" | "updates-check" | "autoUpdateCheck" => {
                    self.tr("Обновления", "Updates")
                }
                _ => self.tr("Данные приложения", "Application data"),
            },
            _ => "",
        }
    }

    fn catalog_settings(
        &self,
        section: &str,
        m: &Modal,
        context: &preferences::catalog::Context<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = if self.english { "en" } else { "ru" };
        let tr = |key: &str| i18n::tr(key, lang);
        let mut page = self.settings_stack();
        if section == "interface" {
            page = page.child(
                self.settings_card().child(
                    self.settings_intro(
                        "bell",
                        self.tr("Уведомления и активность", "Notifications and activity"),
                        self.tr(
                            "Запросы ИИ, события терминала и оповещения Windows",
                            "AI requests, terminal events and Windows alerts",
                        ),
                        self.btn(
                            "notifications",
                            "",
                            self.tr("Настроить", "Configure"),
                            cx,
                            |v, w, cx| v.activity_settings("", w, cx),
                        )
                        .bg(self.c("elevated"))
                        .border_1()
                        .border_color(self.c("control-border"))
                        .child(icon("chevronRight").size(px(12.))),
                    ),
                ),
            );
        }
        let (colors, rows): (Vec<_>, Vec<_>) =
            preferences::catalog::rows(&self.options, section, context)
                .into_iter()
                .partition(|r| r.kind == 5);
        let shortcut = &m.fields.last().unwrap().1;
        let filter = shortcut.read(cx).value().trim().to_lowercase();
        if section == "keyboard" {
            page = page.child(self.pref_search(shortcut, cx).mb(px(2.)));
        }
        let mut current: Option<&str> = None;
        let mut card = self.settings_card();
        for r in rows {
            if section == "keyboard"
                && !filter.is_empty()
                && !format!("{} {}", r.label, r.value)
                    .to_lowercase()
                    .contains(&filter)
            {
                continue;
            }
            let key = r.key.clone();
            if key == "language" {
                continue;
            }
            let title = self.preference_group(section, &key);
            if let Some(previous) = current.replace(title)
                && (previous != title || key == "backup-import")
            {
                page = page.child(self.settings_group(previous, card));
                card = self.settings_card();
            }
            if section == "about" {
                match key.as_str() {
                    "version" => {
                        card = card.child(
                            row()
                                .gap(px(14.))
                                .py(px(14.))
                                .child(img("nex/logo.png").size(px(44.)))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_size(px(16.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child("NexSSH"),
                                        )
                                        .child(div().text_color(self.c("text-2")).child(format!(
                                            "{}  ·  Rust + GPUI",
                                            env!("CARGO_PKG_VERSION")
                                        ))),
                                ),
                        );
                        continue;
                    }
                    "data-path" => {
                        card = card
                            .child(
                                self.setting(
                                    &r.label,
                                    &tr("settings.dataFolderHint"),
                                    self.btn(
                                        "copy-path",
                                        "copy",
                                        &tr("settings.copyPath"),
                                        cx,
                                        |v, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                v.core.data_dir.display().to_string(),
                                            ))
                                        },
                                    )
                                    .justify_center()
                                    .bg(self.c("elevated")),
                                ),
                            )
                            .child(
                                self.btn("show-dir", "folder", &r.value, cx, |v, _, cx| {
                                    cx.reveal_path(&v.core.data_dir)
                                })
                                .w_full()
                                .h(px(36.))
                                .font_family("JetBrains Mono")
                                .text_size(px(11.5))
                                .bg(self.c("hover"))
                                .my(px(8.)),
                            );
                        continue;
                    }
                    "logs-show" => {
                        card = card.child(
                            self.setting(
                                &r.label,
                                &r.hint,
                                row()
                                    .gap(px(6.))
                                    .child(
                                        self.btn("logs-show", "", &r.value, cx, |_, _, cx| {
                                            if let Some(dir) = logger::dir() {
                                                cx.reveal_path(&dir.join("nexssh.log"))
                                            }
                                        })
                                        .bg(self.c("elevated")),
                                    )
                                    .child(
                                        self.btn(
                                            "logs-export",
                                            "",
                                            &tr("logs.save"),
                                            cx,
                                            |v, w, cx| v.export_log(w, cx),
                                        )
                                        .bg(self.c("elevated")),
                                    ),
                            ),
                        );
                        continue;
                    }
                    "updates-check" => {
                        card = card.child(
                            self.setting(
                                self.tr("Статус", "Status"),
                                context.update_status,
                                self.btn(
                                    "updates",
                                    "update",
                                    &self.updater.label(lang),
                                    cx,
                                    |v, w, cx| {
                                        if !v.updater.enabled() {
                                            return;
                                        }
                                        if v.updater.ready() {
                                            let parent = v.modal.take();
                                            v.dialog(Kind::InstallUpdate, w, cx);
                                            v.modal.as_mut().unwrap().return_modal =
                                                parent.map(Box::new);
                                        } else {
                                            v.updater.download_or_check();
                                        }
                                    },
                                )
                                .when(!self.updater.enabled(), |b| b.opacity(0.55))
                                .justify_center()
                                .bg(self.c("elevated")),
                            ),
                        );
                        continue;
                    }
                    "project-home" => {
                        card = card.child(
                            self.btn(
                                "project",
                                "external",
                                &tr("settings.license"),
                                cx,
                                |_, _, cx| cx.open_url("https://github.com/likDanil/NexSSH"),
                            )
                            .text_color(self.c("text-2"))
                            .text_size(px(12.))
                            .mb(px(12.))
                            .bg(self.c("elevated")),
                        );
                        continue;
                    }
                    "keychain-status" => {
                        card = card.child(
                            self.setting(
                                &r.label,
                                "",
                                div()
                                    .text_color(self.c(if self.core.secrets.is_available() {
                                        "green"
                                    } else {
                                        "amber"
                                    }))
                                    .child(r.value),
                            ),
                        );
                        continue;
                    }
                    "autoUpdateCheck" => {}
                    _ => continue,
                }
            }
            if section == "backup" {
                let export = key == "backup-export";
                let mismatch = m.fields[9].1.read(cx).value() != m.fields[10].1.read(cx).value();
                let valid = !m.remember || !mismatch && !m.fields[9].1.read(cx).value().is_empty();
                let action = self
                    .btn(key, "", &r.value, cx, move |v, w, cx| {
                        v.pick_backup(export, w, cx)
                    })
                    .h(px(32.))
                    .w(px(166.))
                    .justify_center()
                    .when(export, |b| {
                        b.bg(self.c("primary")).text_color(self.c("primary-text"))
                    })
                    .when(!export, |b| {
                        b.bg(self.c("elevated"))
                            .border_1()
                            .border_color(self.c("control-border"))
                    })
                    .when(export && !valid, |b| b.opacity(0.45).cursor_not_allowed());
                card = card.child(self.settings_intro(
                    if export { "download" } else { "upload" },
                    &r.label,
                    &r.hint,
                    action,
                ));
                if !export {
                    continue;
                }
                card = card.child(
                    self.setting(
                        &tr("backup.withPasswords"),
                        &tr("backup.withPasswordsHint"),
                        self.switch("with-passwords", m.remember, cx, |v| {
                            let m = v.modal.as_mut().unwrap();
                            m.remember = !m.remember
                        }),
                    )
                    .border_t_1()
                    .when(!m.remember, |d| d.border_b_0()),
                );
                if m.remember {
                    for i in [9, 10] {
                        let (key, _) = &m.fields[i];
                        let hint = if i == 10 && mismatch {
                            tr("backup.passwordMismatch")
                        } else {
                            String::new()
                        };
                        card = card.child(
                            self.setting(
                                &tr(key),
                                &hint,
                                div()
                                    .w(px(286.))
                                    .child(self.secret_control(m, i, false, cx)),
                            )
                            .when(i == 10, |d| d.border_b_0()),
                        );
                    }
                }
                continue;
            }
            let enabled = r.enabled;
            let control = match r.kind {
                1 => {
                    let value = (!r.checked).to_string();
                    self.switch(key.clone(), r.checked, cx, move |v| {
                        if enabled {
                            v.patch(&key, &value)
                        }
                    })
                    .into_any_element()
                }
                8 => self.preference_choices(&r, cx).into_any_element(),
                2 => {
                    let width = if matches!(key.as_str(), "lineHeight" | "scrollback") {
                        160.
                    } else {
                        260.
                    };
                    let options = r.choices.into_iter().map(|c| (c.value, c.label)).collect();
                    self.dropdown(
                        &key.clone(),
                        &r.value,
                        width,
                        options,
                        cx,
                        move |v, value, _, _| {
                            if enabled {
                                v.patch(&key, value)
                            }
                        },
                    )
                    .into_any_element()
                }
                3 | 4 => {
                    let input = &m.fields.iter().find(|(k, _)| k == &key).unwrap().1;
                    div()
                        .w(px(if r.kind == 3 { 260. } else { 90. }))
                        .child(Input::new(input).small().disabled(!enabled))
                        .into_any_element()
                }
                6 if key == "browse-shell" => self
                    .btn(key, "folder", &r.value, cx, |v, w, cx| {
                        v.browse_field(0, w, cx)
                    })
                    .border_1()
                    .border_color(self.c("control-border"))
                    .into_any_element(),
                9 => (row()
                    .gap(px(12.))
                    .child(
                        self.btn("smaller", "minus", "", cx, |v, _, _| {
                            v.font = (v.font - 1.).max(9.);
                            v.save()
                        })
                        .border_1()
                        .border_color(self.c("control-border")),
                    )
                    .child(self.font.to_string())
                    .child(
                        self.btn("larger", "plus", "", cx, |v, _, _| {
                            v.font = (v.font + 1.).min(28.);
                            v.save()
                        })
                        .border_1()
                        .border_color(self.c("control-border")),
                    ))
                .into_any_element(),
                7 if section == "keyboard" => row()
                    .gap(px(5.))
                    .flex_shrink_0()
                    .justify_end()
                    .children(r.value.split(" · ").map(|keys| {
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .line_height(px(23.))
                            .bg(self.c("elevated"))
                            .border_1()
                            .border_color(self.c("control-border"))
                            .rounded(px(6.))
                            .px(px(8.))
                            .child(keys.to_owned())
                    }))
                    .into_any_element(),
                _ => div()
                    .text_color(self.c("text-2"))
                    .max_w(px(390.))
                    .child(r.value.clone())
                    .into_any_element(),
            };
            let hint = if r.key == "connectionClick" && self.double {
                        self.tr("Для нового подключения дважды нажмите на сервер. Чтобы переместить его, перетащите строку.",
                                "Double-click for a new connection. Drag a server to move it.")
                    } else if r.key == "connectionClick" {
                        self.tr(
                            "При открытии одним щелчком перетаскивание серверов отключено.",
                            "Server drag and drop is disabled in single-click mode.",
                        )
                    } else {
                        &r.hint
                    };
            let control = div().when(!enabled, |el| el.opacity(0.5)).child(control);
            let line = if let Some((owner,tree))=self.extension_bus.tree(nexssh_extensions::Slot::Setting) {
                let item=serde_json::json!({"id":r.key,"label":r.label,"hint":hint,"checked":r.checked,"enabled":enabled,"kind":r.kind});
                self.tree_for_item(owner,&format!("pref-{}",r.key),tree,&mut Some(control),&item,cx)
            } else {
                self.setting(&r.label,hint,control)
                    .when(section == "keyboard" && r.kind == 7, |r| r.min_h(px(46.)).py(px(9.)))
            };
            card=card.child(line);
            if r.key == "connectionClick" {
                card = card.child(self.navigation_settings(cx));
            }
            if r.key == "highlightKeywords" {
                let mut palette = div().flex().flex_col().py(px(12.)).gap(px(10.));
                for entries in colors.chunks(if self.viewport_width < 1000. { 2 } else { 3 }) {
                    palette =
                        palette.child(row().gap(px(18.)).children(entries.iter().map(|color| {
                            row()
                                .flex_1()
                                .gap(px(6.))
                                .justify_between()
                                .text_size(px(13.))
                                .when(!color.enabled, |d| d.opacity(0.5))
                                .child(color.label.clone())
                                .child(self.color_button(
                                    &color.key,
                                    &color.label,
                                    &color.value,
                                    color.enabled,
                                    cx,
                                ))
                        })));
                }
                card = card.child(palette);
            }
        }
        if let Some(title) = current {
            page = page.child(self.settings_group(title, card));
        }
        match section {
            "interface" => page.child(self.settings_group(
                self.tr("Клавиатура", "Keyboard"),
                self.keyboard_settings(cx),
            )),
            "keyboard" if current.is_none() => page.child(
                self.settings_card()
                    .py(px(20.))
                    .items_center()
                    .text_color(self.c("text-2"))
                    .child(self.tr("Команды не найдены", "No commands found")),
            ),
            _ => page,
        }
    }

    pub(crate) fn ui_settings_titles(&self)->[&'static str;12] {
        if self.english {
            [
                "General",
                "Interface",
                "Terminal",
                "Files",
                "Keyboard shortcuts",
                "AI agents",
                "Notifications",
                "Backup",
                "About",
                "Connections",
                "NexSSH Remote",
                "Extensions",
            ]
        } else {
            [
                "Общие",
                "Интерфейс",
                "Терминал",
                "Файлы",
                "Сочетания клавиш",
                "ИИ-агенты",
                "Уведомления",
                "Резервная копия",
                "О программе",
                "Подключения",
                "NexSSH Remote",
                "Расширения",
            ]
        }
    }

    pub(crate) fn ui_open_settings_page(&mut self, page:usize,w:&mut Window,cx:&mut Context<Self>){
        if page>=self.ui_settings_titles().len(){return;}
        if self.modal.is_none(){self.dialog(Kind::Settings,w,cx);}
        if let Some(m)=self.modal.as_mut().filter(|m|matches!(m.kind,Kind::Settings)){
            m.page=page;
            m.scroll=ScrollHandle::new();
            m.pick=None;
            m.error.clear();
            w.focus(&self.focus);
            cx.notify();
        }
    }

    pub(super) fn preferences(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        use nexssh_extensions::Slot;
        let tabs=self.ui_settings_titles();
        let summaries = [
            self.tr(
                "Язык, тема и поведение приложения",
                "Language, theme and application behavior",
            ),
            self.tr(
                "Настройте рабочее пространство NexSSH",
                "Customize your NexSSH workspace",
            ),
            self.tr(
                "Оболочка, курсор и подсветка текста",
                "Shell, cursor and text highlighting",
            ),
            self.tr(
                "Открытие файлов, сортировка и выбор редактора",
                "Opening files, sorting and choosing an editor",
            ),
            self.tr(
                "Быстрые команды для работы с вкладками и терминалом",
                "Shortcuts for tabs and the terminal",
            ),
            self.tr(
                "Доступ агентов к серверам и подключение клиентов",
                "Agent access to servers and client configuration",
            ),
            self.tr(
                "Запросы ИИ, события терминала и оповещения Windows",
                "AI requests, terminal events and Windows alerts",
            ),
            self.tr(
                "Экспорт и восстановление данных NexSSH",
                "Export and restore NexSSH data",
            ),
            self.tr(
                "Версия приложения и расположение данных",
                "Application version and data location",
            ),
            self.tr(
                "Восстановление вкладок и повторное подключение по SSH",
                "Tab restoration and SSH reconnection",
            ),
            self.tr(
                "Управление с телефона или из браузера",
                "Access from a phone or browser",
            ),
            self.tr("Темы, команды и панели для NexSSH", "Themes, commands and panels for NexSSH"),
        ];
        let narrow = self.viewport_width < 890.;
        let rail_width = if narrow { 200. } else { 246. };
        let gutter = if narrow { 18. } else { 40. };
        // GPUI measures wrapped text before applying a percentage container's max width.
        // Supply the final width up front, including both borders of the content pane.
        let width = (self.viewport_width - rail_width - 2. * gutter - 2.).clamp(0., 780.);
        let mut body = div()
            .w(px(width))
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .pt(px(28.))
            .pb(px(44.))
            .when(m.page != EXTENSIONS, |body| {
                body.child(
                    div()
                        .text_size(px(24.))
                        .line_height(px(32.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tabs[m.page]),
                )
                .child(
                    div()
                        .mt(px(5.))
                        .mb(px(24.))
                        .text_size(px(14.))
                        .text_color(self.c("text-2"))
                        .child(summaries[m.page]),
                )
            });
        if m.page == 0 {
            let mut languages = row().p(px(3.)).rounded(px(9.)).bg(self.c("hover"));
            for (i, label) in [self.tr("Как в системе", "System"), "English", "Русский"]
                .into_iter()
                .enumerate()
            {
                let active = if self.system_language {
                    0
                } else if self.english {
                    1
                } else {
                    2
                };
                languages = languages.child(
                    self.segment(
                        &format!("lang{i}"),
                        label,
                        active == i,
                        cx,
                        move |v, w, cx| {
                            v.system_language = i == 0;
                            v.english = i == 1 || (i == 0 && system_english());
                            v.set_language(w, cx);
                            v.save()
                        },
                    )
                    .px(px(12.)),
                )
            }
            let appearance = self
                .settings_card()
                .child(self.setting(self.tr("Язык", "Language"), "", languages))
                .child(
                    div()
                        .mt(px(12.))
                        .mb(px(10.))
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(self.tr("Тема", "Theme")),
                );
            let mut themes = row().gap(px(10.)).flex_shrink_0();
            let names = if self.english {
                ["System", "Light", "Gray", "Black", "Navy"]
            } else {
                ["Системная", "Светлая", "Серая", "Чёрная", "Синяя"]
            };
            for (i, name) in names.into_iter().enumerate() {
                const PREVIEWS: [[u32; 4]; 5] = include!(concat!(env!("OUT_DIR"), "/previews.rs"));
                let [bg, surface, fg, accent] = PREVIEWS[i];
                let chosen = if self.system_theme {
                    i == 0
                } else {
                    i == self.theme + 1
                };
                let mut swatch = div()
                    .relative()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .h(px(if narrow { 60. } else { 78. }))
                    .w_full()
                    .rounded(px(9.))
                    .bg(rgb(bg))
                    .border_1()
                    .border_color(self.c("border"))
                    .when(i == 0, |r| {
                        r.child(
                            div()
                                .absolute()
                                .right_0()
                                .top_0()
                                .bottom_0()
                                .w_1_2()
                                .rounded_r(px(8.))
                                .bg(rgb(surface)),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .left(relative(0.28))
                            .top(relative(0.3))
                            .right_0()
                            .bottom_0()
                            .rounded_tl(px(6.))
                            .rounded_br(px(8.))
                            .bg(rgb(surface)),
                    );
                if chosen {
                    swatch = swatch
                        .child(
                            div()
                                .absolute()
                                .inset(px(-5.))
                                .rounded(px(12.))
                                .border_2()
                                .border_color(self.c("green")),
                        )
                        .child(
                            row()
                                .absolute()
                                .right(px(6.))
                                .bottom(px(6.))
                                .size(px(17.))
                                .justify_center()
                                .rounded_full()
                                .bg(self.c("green"))
                                .child(icon("check").size(px(13.)).text_color(self.c("frame"))),
                        )
                }
                for (len, color) in [(0.23, accent), (0.37, fg), (0.29, fg)] {
                    swatch = swatch.child(
                        div()
                            .ml(relative(0.36))
                            .my(px(2.5))
                            .h(px(3.))
                            .w(relative(len))
                            .rounded_full()
                            .bg(rgb(color)),
                    )
                }
                themes = themes.child(
                    div()
                        .id(SharedString::from(format!("theme{i}")))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(self.c(if chosen { "text" } else { "text-2" }))
                        .cursor_pointer()
                        .child(swatch)
                        .child(name)
                        .on_click(cx.listener(move |v, _: &ClickEvent, w, cx| {
                            v.system_theme = i == 0;
                            v.theme = if i == 0 { system_theme(w) } else { i - 1 };
                            Theme::change(
                                if v.theme == 0 {
                                    ThemeMode::Light
                                } else {
                                    ThemeMode::Dark
                                },
                                Some(w),
                                cx,
                            );
                            v.save();
                            cx.notify()
                        })),
                )
            }
            body = body.child(appearance.child(themes).pb(px(14.)).mb(px(20.)));
        }
        use preferences::catalog;
        let unavailable = self.tr("Пока недоступно в GPUI", "Unavailable in GPUI");
        let keychain = self
            .core
            .secrets
            .unavailable_reason()
            .unwrap_or_else(|| self.tr("Доступно", "Available").to_string());
        let lang = if self.english { "en" } else { "ru" };
        let mut update_status = self.updater.status(lang);
        if !self.options.boolean("autoUpdateCheck")
            && update_status == i18n::tr("update.idle", lang)
        {
            update_status = i18n::tr("update.idleManual", lang);
        }
        let context = catalog::Context {
            fonts: Some(&self.fonts),
            shells: &self.shells,
            editors: &self.editors,
            data_dir: &self.core.data_dir,
            agents_status: unavailable,
            servers: &self.servers.servers,
            update_status: &update_status,
            keychain_status: &keychain,
            #[cfg(windows)]
            start_with_windows: self.start_with_windows,
        };
        let section = if m.page == EXTENSIONS {
            "extensions"
        } else if m.page == REMOTE {
            "remote"
        } else if m.page == CONNECTIONS {
            "connections"
        } else if m.page == NOTIFICATIONS {
            "notifications"
        } else {
            catalog::SECTIONS[m.page - usize::from(m.page > NOTIFICATIONS)]
        };
        let page = match section {
            "extensions" => self.extension_settings(width, cx),
            "agents" => self.agent_settings(m, cx),
            "remote" => self.remote_settings(cx),
            "files" => self.file_settings(m, &context, cx),
            "connections" => self.link_settings(false, cx),
            "notifications" => self.notification_preferences(m, cx),
            _ => self.catalog_settings(section, m, &context, cx),
        };
        body = body.child(page);
        let search = &m.fields[m.fields.len() - 2].1;
        let query = search.read(cx).value().trim().to_lowercase();
        let keywords = [
            "тема светлая темная тёмная цвет язык theme language",
            "уведомления notifications клавиатура раскладка пароль индикаторы caps lock password keyboard layout",
            "shell powershell cmd оболочка цвет подсветка шрифт font",
            "sftp s3 передача файлов список файлов программы расширения ассоциации file transfers file list editor programs extensions associations",
            "клавиатура горячие shortcuts hotkeys",
            "mcp codex claude cursor токен порт разрешения tunnel доступ approval permissions api",
            "звук шаблоны исключения индикаторы пауза сигнал bel ввод подтверждения подсветка панель задач sound patterns exclusions taskbar prompts",
            "пароль импорт экспорт password import export",
            "папка обновления версия update version",
            "ssh повтор таймер обрыв автоподключение reconnect restore",
            "браузер телефон удалённое управление browser mobile remote qr web",
            "расширения плагины темы команды extensions plugins themes wasm rust nexext",
        ];
        let symbols = [
            "settings", "sidebar", "terminal", "folder", "key", "sparkle", "bell", "download",
            "info", "refresh", "globe", "extensions",
        ];
        let mut nav = div()
            .id("preferences-nav")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.));
        let mut any = false;
        for (title, pages) in [
            (
                self.tr("Приложение", "Application"),
                &[0usize, 1, CONNECTIONS, 6, 4][..],
            ),
            (self.tr("Инструменты", "Tools"), &[2, 3, 5, REMOTE, EXTENSIONS][..]),
            (self.tr("Данные и версия", "Data and version"), &[7, 8][..]),
        ] {
            let mut first = true;
            for &i in pages {
                if !query.is_empty()
                    && !format!("{} {} {}", tabs[i], summaries[i], keywords[i])
                        .to_lowercase()
                        .contains(&query)
                {
                    if matches!(i, NOTIFICATIONS | CONNECTIONS | REMOTE | EXTENSIONS) {
                        continue;
                    }
                    let name = catalog::SECTIONS[i - usize::from(i > NOTIFICATIONS)];
                    if !catalog::rows(&self.options, name, &context)
                        .iter()
                        .any(|r| {
                            format!("{} {} {}", r.label, r.hint, r.key)
                                .to_lowercase()
                                .contains(&query)
                                || (name == "files"
                                    && r.choices
                                        .iter()
                                        .any(|c| c.label.to_lowercase().contains(&query)))
                        })
                    {
                        continue;
                    }
                }
                if first {
                    nav = nav.child(
                        div()
                            .flex_shrink_0()
                            .mt(px(20.))
                            .mb(px(5.))
                            .pl(px(12.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(self.c("text-2"))
                            .child(title),
                    );
                    first = false;
                    any = true;
                }
                let active = i == m.page;
                nav = nav.child(
                    self.btn(
                        format!("pref-{i}"),
                        symbols[i],
                        tabs[i],
                        cx,
                        move |v, w, cx| {
                            let m = v.modal.as_mut().unwrap();
                            m.page = i;
                            m.scroll = ScrollHandle::new();
                            m.pick = None;
                            m.error.clear();
                            w.focus(&v.focus);
                            cx.notify();
                        },
                    )
                    .w_full()
                    .h(px(36.))
                    .px(px(12.))
                    .gap(px(11.))
                    .text_size(px(14.))
                    .when(active, |r| {
                        r.bg(self.c("active"))
                            .font_weight(FontWeight::SEMIBOLD)
                            .relative()
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top(px(9.))
                                    .w(px(3.))
                                    .h(px(18.))
                                    .rounded(px(2.))
                                    .bg(self.c("green")),
                            )
                    }),
                );
            }
        }
        if !any {
            nav = nav.child(
                div()
                    .p_3()
                    .text_color(self.c("text-2"))
                    .child(self.tr("Разделы не найдены", "No sections found")),
            );
        }
        let back = if m.return_modal.is_some() {
            self.tr("К серверу", "Back to server")
        } else {
            self.tr("Вернуться в NexSSH", "Back to NexSSH")
        };
        let rail = div()
            .flex()
            .flex_col()
            .h_full()
            .flex_shrink_0()
            .w(px(rail_width))
            .px(px(10.))
            .pb(px(10.))
            .child(
                self.btn("return-settings", "back", back, cx, |v, w, cx| {
                    v.dismiss(w, cx)
                })
                .h(px(36.))
                .mb(px(12.))
                .when(!narrow, |r| {
                    r.child(div().flex_1()).child(
                        div()
                            .text_size(px(11.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(self.c("border"))
                            .px(px(5.))
                            .text_color(self.c("text-2"))
                            .child("Esc"),
                    )
                }),
            )
            .child(self.pref_search(search, cx))
            .child(nav);
        let content = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(self.c("surface"))
            .rounded_tl(px(14.))
            .border_1()
            .border_color(self.c("border"))
            .child(
                div()
                    .id(SharedString::from(format!("prefs{}", m.page)))
                    .track_scroll(&m.scroll)
                    .overflow_y_scroll()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(gutter))
                    .child(body),
            )
            .child(
                div()
                    .absolute()
                    .top(px(12.))
                    .bottom(px(12.))
                    .right(px(3.))
                    .w(px(10.))
                    .child(Scrollbar::vertical(&m.scroll).scrollbar_show(ScrollbarShow::Always)),
            )
            .when(!m.error.is_empty(), |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .p_2()
                        .bg(self.c("surface"))
                        .text_color(self.c("red"))
                        .child(m.error.clone()),
                )
            });
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(self.c("frame"))
            .flex()
            .flex_col()
            .child(
                row()
                    .id("settings-title")
                    .h(px(40.))
                    .flex_shrink_0()
                    .pl(px(20.))
                    .gap(px(10.))
                    .child(
                        div()
                            .h_full()
                            .flex()
                            .items_center()
                            .window_control_area(WindowControlArea::Drag)
                            .child(img("nex/logo.png").size(px(19.))),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.tr("Настройки", "Settings")),
                    )
                    .child(self.window_drag())
                    .child(self.window_buttons(cx)),
            )
            .child({
                let rail=self.compose_extensions(Slot::SettingsNav,rail,cx);
                let content=self.compose_extensions(Slot::SettingsPage,content,cx);
                let page=row().min_h_0().flex_1().child(rail).child(content);
                self.compose_extensions(Slot::Settings,page,cx)
            })
    }

    fn pref_search(&self, field: &Entity<InputState>, cx: &mut Context<Self>) -> Div {
        let input = field.clone();
        row()
            .h(px(34.))
            .flex_shrink_0()
            .px(px(10.))
            .gap(px(5.))
            .rounded(px(9.))
            .bg(self.c("input"))
            .border_1()
            .border_color(self.c("control-border"))
            .child(icon("search"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(field).small().appearance(false).bordered(false)),
            )
            .when(!field.read(cx).value().is_empty(), |r| {
                r.child(
                    self.btn(
                        format!("clear-{:?}", field.entity_id()),
                        "x",
                        "",
                        cx,
                        move |_, w, cx| input.update(cx, |f, cx| f.set_value("", w, cx)),
                    )
                    .size(px(20.)),
                )
            })
    }
}
pub fn system_english() -> bool {
    !sys_locale::get_locale()
        .unwrap_or_default()
        .starts_with("ru")
}
pub fn system_theme(w: &Window) -> usize {
    if matches!(
        w.appearance(),
        WindowAppearance::Light | WindowAppearance::VibrantLight
    ) {
        0
    } else {
        1
    }
}

pub(super) enum QuickRow<'a> {
    Bucket(&'a buckets::Profile),
    Group(&'a str, usize, bool),
    Server(&'a Server),
}
impl Client {
    pub(super) fn file_menu(&self, file: &str, cx: &mut Context<Self>) -> Div {
        let lang = if self.english { "en" } else { "ru" };
        let tr = |key| i18n::tr(key, lang);
        let files = self.files.as_ref();
        let dir = files
            .and_then(|f| f.entries.iter().find(|e| e.name == sftp::base_name(file)))
            .is_some_and(crate::files::directory);
        let top = files
            .map_or(40., |f| f.menu_y)
            .min(self.viewport_height - 255.)
            .max(40.);
        let path = file.to_string();
        let separator = || {
            div()
                .h(px(1.))
                .my(px(5.))
                .mx(px(3.))
                .bg(self.c("border-soft"))
        };
        let mut menu = self
            .panel((self.files_width - 12.).min(320.))
            .absolute()
            .top(px(top))
            .right(px(12.))
            .rounded(px(10.))
            .p(px(5.))
            .bg(self.c("elevated"))
            .child(
                self.btn(
                    "file-open",
                    if dir { "folder" } else { "edit" },
                    if dir {
                        self.tr("Открыть", "Open")
                    } else {
                        self.tr("Редактировать", "Edit")
                    },
                    cx,
                    move |v, w, cx| {
                        v.dismiss(w, cx);
                        if dir {
                            v.list_files(path.clone(), None)
                        } else {
                            v.edit_remote(path.clone())
                        }
                    },
                )
                .when(!dir, |r| {
                    r.child(
                        div()
                            .flex_1()
                            .text_right()
                            .text_color(self.c("text-3"))
                            .child("F4"),
                    )
                }),
            )
            .child(separator());
        for (i, (key, symbol, kind, hint)) in [
            (
                "files.download",
                "download",
                Kind::Download(file.into()),
                "",
            ),
            ("files.rename", "edit", Kind::Rename(file.into()), "F2"),
            ("files.permissions", "lock", Kind::Mode(file.into()), ""),
        ]
        .into_iter()
        .enumerate()
        {
            menu = menu.child(
                self.btn(
                    format!("file-action{i}"),
                    symbol,
                    &tr(key),
                    cx,
                    move |v, w, cx| v.dialog(kind.clone(), w, cx),
                )
                .child(
                    div()
                        .flex_1()
                        .text_right()
                        .text_color(self.c("text-3"))
                        .child(hint),
                ),
            );
            if i == 0 {
                menu = menu.child(separator())
            }
        }
        let copy = file.to_owned();
        let remove = file.to_owned();
        menu = menu
            .child(self.btn(
                "copy-path",
                "copy",
                &tr("files.copyPath"),
                cx,
                move |v, w, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    v.dismiss(w, cx);
                },
            ))
            .child(separator())
            .child(
                self.btn(
                    "file-delete",
                    "trash",
                    &tr("common.delete"),
                    cx,
                    move |v, w, cx| v.dialog(Kind::Remove(remove.clone()), w, cx),
                )
                .text_color(self.c("red"))
                .child(div().flex_1().text_right().child("Del")),
            );
        self.backdrop(cx).pt_0().bg(rgba(0)).child(menu)
    }
    fn duplicate_tab(&mut self, id: SessionId, w: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        let Some(t) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        if let Some(b) = &t.bucket {
            self.duplicate_bucket(b.profile.clone(), b.chosen.clone(), b.path.clone(), w, cx)
        } else if let Some(shell) = t.local_shell.clone() {
            self.start(None, Some((t.title.clone(), shell)), w, cx)
        } else {
            let shell = match t.pending_target.as_ref().map(|v| self.restored_shell(v)) {
                Some(Ok(shell)) => shell,
                Some(Err(message)) => {
                    self.notice = message;
                    cx.notify();
                    return;
                }
                None => None,
            };
            self.connect(t.server.clone(), shell, w, cx);
        }
        self.next_prompt(w, cx)
    }
    pub(super) fn tab_options(&self, id: SessionId, m: &Modal, cx: &mut Context<Self>) -> Div {
        let x = m
            .anchor
            .map_or(8., |p| f32::from(p.x) - 12.)
            .clamp(6., self.viewport_width - 298.);
        let pinned = self.tabs.iter().any(|t| t.id == id && t.pinned);
        let mut menu = self
            .panel(292.)
            .absolute()
            .left(px(x))
            .top(px(36.))
            .rounded(px(8.))
            .p(px(7.))
            .gap(px(2.))
            .bg(self.c("elevated"))
            .child(self.btn(
                "pin-tab",
                "pin",
                if pinned {
                    self.tr("Открепить вкладку", "Unpin tab")
                } else {
                    self.tr("Закрепить вкладку", "Pin tab")
                },
                cx,
                move |v, w, cx| {
                    v.dismiss(w, cx);
                    if let Some(from) = v.tabs.iter().position(|t| t.id == id) {
                        let mut tab = v.tabs.remove(from);
                        tab.pinned = !tab.pinned;
                        let boundary = v.tabs.partition_point(|t| t.pinned);
                        v.tabs.insert(boundary, tab);
                        v.sync_tab_view();
                        if let Some(i) = v.tabs.iter().position(|t| Some(t.id) == v.active) {
                            v.tabs_scroll.scroll_to_item(i)
                        }
                    }
                },
            ))
            .when(
                self.tabs
                    .iter()
                    .any(|t| t.remote && t.id == id && t.bucket.is_none()),
                |r| {
                    r.child(self.btn(
                        "retry-one",
                        "refresh",
                        self.tr("Переподключиться", "Reconnect"),
                        cx,
                        move |v, w, cx| {
                            v.dismiss(w, cx);
                            v.retry(id, false, w, cx)
                        },
                    ))
                },
            )
            .when(
                self.tabs.iter().any(|t| {
                    t.remote && t.bucket.is_none() && t.status == SessionStatus::Disconnected
                }),
                |r| {
                    r.child(self.btn(
                        "retry-all",
                        "refresh",
                        self.tr(
                            "Подключить все отключённые SSH",
                            "Reconnect disconnected SSH tabs",
                        ),
                        cx,
                        |v, w, cx| {
                            v.dismiss(w, cx);
                            for t in &mut v.tabs {
                                if t.remote
                                    && t.bucket.is_none()
                                    && t.status == SessionStatus::Disconnected
                                {
                                    t.link.queued = true;
                                    t.link.quiet = false;
                                }
                            }
                            v.tick_links(w, cx);
                        },
                    ))
                },
            )
            .when(
                self.tabs
                    .iter()
                    .any(|t| t.link.next.is_some() || t.link.auto || t.link.queued),
                |r| {
                    r.child(self.btn(
                        "cancel-retries",
                        "x",
                        self.tr(
                            "Отменить все автоподключения",
                            "Cancel all automatic connections",
                        ),
                        cx,
                        |v, w, cx| {
                            v.dismiss(w, cx);
                            let ids = v
                                .tabs
                                .iter()
                                .filter(|t| t.link.next.is_some() || t.link.auto || t.link.queued)
                                .map(|t| t.id)
                                .collect::<Vec<_>>();
                            for id in ids {
                                v.cancel_retry(id);
                            }
                        },
                    ))
                },
            )
            .child(self.btn(
                "duplicate-tab",
                "duplicate",
                self.tr("Дублировать вкладку", "Duplicate tab"),
                cx,
                move |v, w, cx| v.duplicate_tab(id, w, cx),
            ))
            .when(!pinned, |r| {
                r.child(self.btn(
                    "close-tab",
                    "x",
                    self.tr("Закрыть вкладку", "Close tab"),
                    cx,
                    move |v, w, cx| {
                        v.modal = None;
                        w.focus(&v.focus);
                        v.close(id, w, cx);
                        if v.modal.is_none() {
                            v.next_prompt(w, cx)
                        }
                    },
                ))
            });
        if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
            for (action, ru, en) in [
                ("others", "Закрыть остальные", "Close others"),
                ("right", "Закрыть справа", "Close to the right"),
                ("disconnected", "Закрыть отключённые", "Close disconnected"),
            ] {
                let targets = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(i, t)| {
                        !t.pinned
                            && match action {
                                "others" => t.id != id,
                                "right" => *i > index,
                                _ => {
                                    t.bucket.is_none()
                                        && matches!(
                                            t.status,
                                            SessionStatus::Closed | SessionStatus::Disconnected
                                        )
                                        && t.link.next.is_none()
                                        && !t.link.queued
                                }
                            }
                    })
                    .map(|(_, t)| t.slot)
                    .collect::<Vec<_>>();
                if !targets.is_empty() {
                    let caption = format!("{} · {}", self.tr(ru, en), targets.len());
                    menu = menu.child(self.btn(
                        format!("close-{action}"),
                        "x",
                        &caption,
                        cx,
                        move |v, w, cx| {
                            v.modal = None;
                            w.focus(&v.focus);
                            v.close_set(targets.clone(), false, w, cx)
                        },
                    ));
                }
            }
        }
        self.backdrop(cx).pt_0().bg(rgba(0)).child(menu)
    }
    pub(super) fn session_menu(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        let Some(tab) = self.current() else {
            return self.backdrop(cx).bg(rgba(0));
        };
        let id = tab.id;
        let mut menu = self
            .panel(210.)
            .absolute()
            .p(px(8.))
            .gap(px(4.))
            .rounded(px(10.));
        let extra = m.page != 0;
        if extra {
            menu = menu
                .child(self.btn(
                    "menu-back",
                    "back",
                    self.tr("Назад", "Back"),
                    cx,
                    |v, _, _| v.modal.as_mut().unwrap().page = 0,
                ))
                .child(self.btn(
                    "open-tabs",
                    "terminal",
                    self.tr("Открытые вкладки", "Open tabs"),
                    cx,
                    |v, w, cx| v.dialog(Kind::Tabs, w, cx),
                ))
                .child(self.btn(
                    "duplicate",
                    "duplicate",
                    self.tr("Дублировать вкладку", "Duplicate tab"),
                    cx,
                    move |v, w, cx| v.duplicate_tab(id, w, cx),
                ))
                .child(self.btn(
                    "log",
                    "activity",
                    self.tr("Журнал соединения", "Connection log"),
                    cx,
                    |v, w, cx| v.dialog(Kind::Log, w, cx),
                ));
            if tab.remote {
                menu = menu.child(self.btn(
                    "forward",
                    "forward",
                    self.tr("Проброс портов", "Port forwarding"),
                    cx,
                    |v, w, cx| v.dialog(Kind::Forward, w, cx),
                ));
            }
        } else {
            let restart = if tab.remote {
                self.tr("Переподключиться", "Reconnect")
            } else {
                self.tr("Перезапустить", "Restart")
            };
            menu = menu
                .child(self.btn(
                    "session-restart",
                    "refresh",
                    restart,
                    cx,
                    move |v, w, cx| {
                        if v.current().is_some_and(|t| t.pending_target.is_some()) {
                            v.dismiss(w, cx);
                            return v.resume_tab(w, cx);
                        }
                        v.retry(id, false, w, cx);
                        v.dismiss(w, cx)
                    },
                ))
                .child(self.btn(
                    "session-copy",
                    "copy",
                    self.tr("Копировать экран", "Copy screen"),
                    cx,
                    |v, w, cx| {
                        if let Some(t) = v.current() {
                            let text = t.term.lock().unwrap().parser.screen().contents();
                            if !text.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }
                        }
                        v.dismiss(w, cx)
                    },
                ));
            if !tab.term.lock().unwrap().selected().is_empty() {
                menu = menu.child(self.btn(
                    "copy-selection",
                    "copy",
                    self.tr("Копировать выделение", "Copy selection"),
                    cx,
                    |v, w, cx| {
                        if let Some(t) = v.current() {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                t.term.lock().unwrap().selected(),
                            ));
                        }
                        v.dismiss(w, cx)
                    },
                ));
            }
            menu = menu
                .child(self.btn(
                    "find",
                    "search",
                    self.tr("Найти в терминале", "Find in terminal"),
                    cx,
                    |v, w, cx| v.dialog(Kind::Search, w, cx),
                ))
                .child(self.btn(
                    "session-paste",
                    "paste",
                    self.tr("Вставить", "Paste"),
                    cx,
                    |v, w, cx| {
                        v.dismiss(w, cx);
                        if v.modal.is_none() {
                            v.paste(w, cx)
                        }
                    },
                ));
            if tab.remote {
                menu = menu.child(self.btn(
                    "sftp",
                    "folder",
                    self.tr("Файлы", "Files"),
                    cx,
                    |v, w, cx| {
                        if v.files.is_some() {
                            v.files = None
                        } else {
                            v.show_files()
                        }
                        v.dismiss(w, cx)
                    },
                ));
            }
            if self.integration.hidden && self.command_text().is_some() {
                menu = menu.child(self.btn(
                    "show-commands",
                    "terminal",
                    self.tr("Открыть команды ИИ", "Show AI commands"),
                    cx,
                    |v, w, cx| {
                        v.integration.hidden = false;
                        v.commands_collapsed = false;
                        v.dismiss(w, cx)
                    },
                ));
            }
            menu = menu.child(
                self.btn(
                    "more-session",
                    "more",
                    self.tr("Ещё", "More"),
                    cx,
                    |v, _, _| v.modal.as_mut().unwrap().page = 1,
                )
                .child(div().flex_1())
                .child(icon("chevronRight")),
            );
        }
        menu = if let Some(p) = m.anchor {
            menu.left(px(f32::from(p.x).clamp(6., self.viewport_width - 216.)))
                .top(px(
                    f32::from(p.y).clamp(6., (self.viewport_height - 300.).max(6.))
                ))
        } else {
            menu.right(px(150.)).top(px(40.))
        };
        self.backdrop(cx).pt_0().bg(rgba(0)).child(menu)
    }

    pub(super) fn quit_menu(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        let lang = if self.english { "en" } else { "ru" };
        let tr = |k| i18n::tr(k, lang);
        let hint = if self.tray_available {
            self.tr("В трее сеансы останутся подключёнными. Чтобы вернуться, нажмите на значок NexSSH. При выходе все сеансы завершатся.","Sessions stay connected in the tray. Click the NexSSH icon to return. Quitting ends all sessions.")
        } else {
            self.tr(
                "При выходе все сеансы завершатся.",
                "Quitting ends all sessions.",
            )
        };
        let check = |on: bool| {
            row()
                .size(px(16.))
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .border_color(self.c(if on { "primary" } else { "control-border" }))
                .when(on, |b| {
                    b.bg(self.c("primary")).child(
                        icon("check")
                            .size(px(13.))
                            .text_color(self.c("primary-text")),
                    )
                })
        };
        let mut buttons = row().justify_end().gap_2().child(self.btn(
            "cancel-quit",
            "",
            &tr("common.cancel"),
            cx,
            |v, w, cx| v.dismiss(w, cx),
        ));
        if self.tray_available {
            buttons = buttons.child(
                self.btn("tray", "", &tr("close.toTray"), cx, |v, w, cx| {
                    if window_frame::hide(w, v.english) {
                        if v.modal.as_ref().is_some_and(|m| m.remember_close) {
                            v.options.value["closeAction"] = "tray".into();
                            v.save();
                        }
                        v.dismiss(w, cx);
                    } else {
                        v.tray_available = false;
                        v.modal.as_mut().unwrap().error = v
                            .tr(
                                "Не удалось создать значок в трее.",
                                "Could not add the tray icon.",
                            )
                            .into();
                    }
                })
                .bg(self.c("elevated"))
                .border_1()
                .border_color(self.c("control-border")),
            );
        }
        buttons = buttons.child(
            self.btn("submit", "", &tr("close.quit"), cx, |v, w, cx| {
                v.submit(w, cx)
            })
            .px(px(15.))
            .bg(self.c("primary"))
            .text_color(self.c("primary-text")),
        );
        let panel = self
            .panel(430.)
            .p(px(20.))
            .gap(px(14.))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("close.title")),
            )
            .child(
                div()
                    .line_height(px(19.))
                    .text_color(self.c("text-2"))
                    .child(hint),
            )
            .child(
                row()
                    .id("restore-on-exit")
                    .cursor_pointer()
                    .gap_2()
                    .child(check(m.remember))
                    .child(tr("settings.restoreTabs"))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let m = v.modal.as_mut().unwrap();
                        m.remember = !m.remember;
                        cx.notify()
                    })),
            )
            .when(m.remember, |r| {
                r.child(self.setting(
                    self.tr("При запуске", "On startup"),
                    "",
                    self.startup(true, cx),
                ))
            })
            .child(
                row()
                    .id("remember-close")
                    .cursor_pointer()
                    .gap_2()
                    .child(check(m.remember_close))
                    .child(tr("close.remember"))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let m = v.modal.as_mut().unwrap();
                        m.remember_close = !m.remember_close;
                        cx.notify()
                    })),
            )
            .when(!m.error.is_empty(), |r| {
                r.child(div().text_color(self.c("red")).child(m.error.clone()))
            })
            .child(buttons);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000080))
            .flex()
            .items_center()
            .justify_center()
            .child(panel)
    }
    pub(super) fn launch_menu(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        let lang = if self.english { "en" } else { "ru" };
        let tr = |key| i18n::tr(key, lang);
        let menu = if matches!(m.kind, Kind::NewTab) {
            let show_servers = !self.sidebar && self.active.is_some();
            self.panel(210.)
                .absolute()
                .left(px(m
                    .anchor
                    .map_or(6., |p| f32::from(p.x))
                    .clamp(6., (self.viewport_width - 216.).max(6.))))
                .top(px(40.))
                .h(px(if show_servers { 120. } else { 86. }))
                .p(px(8.))
                .gap(px(4.))
                .child(self.btn(
                    "new-quick",
                    "zap",
                    &tr("nav.quickConnect"),
                    cx,
                    |v, w, cx| v.dialog(Kind::Quick, w, cx),
                ))
                .child(self.btn(
                    "new-local",
                    "terminal",
                    &tr("nav.localTerminal"),
                    cx,
                    |v, w, cx| {
                        v.modal = None;
                        v.connect(None, None, w, cx);
                        v.next_prompt(w, cx)
                    },
                ))
                .when(show_servers, |menu| {
                    menu.child(self.btn(
                        "overview-home",
                        "server",
                        self.tr("Серверы", "Servers"),
                        cx,
                        |v, w, cx| {
                            v.modal = None;
                            v.select(None, w, cx);
                            v.next_prompt(w, cx)
                        },
                    ))
                })
        } else {
            let y = if self.compact { 79. } else { 176. };
            let mut list = div()
                .id("shell-list")
                .overflow_y_scroll()
                .min_h_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.));
            let default = self.options.text("localShell");
            let mut profiles = self
                .shells
                .iter()
                .map(|s| (s.id.as_str(), s.name.clone()))
                .collect::<Vec<_>>();
            if !self.options.text("localShellCommand").is_empty() {
                profiles.push(("custom", tr("settings.shellCustom")));
            }
            for (i, (id, name)) in profiles.iter().enumerate() {
                list = list.child(
                    self.btn(
                        format!("shell-{i}"),
                        "terminal",
                        name,
                        cx,
                        move |v, w, cx| {
                            v.modal = None;
                            v.connect(None, Some(i), w, cx);
                            v.next_prompt(w, cx)
                        },
                    )
                    .when(
                        if default.is_empty() {
                            i == 0
                        } else {
                            *id == default
                        },
                        |r| r.bg(self.c("active")),
                    ),
                );
            }
            self.panel((self.sidebar_width - 20.).max(246.))
                .absolute()
                .left(px(10.))
                .top(px(y))
                .h(px(
                    (84. + 32. * profiles.len() as f32).min(self.viewport_height - y - 12.)
                ))
                .bg(self.c("elevated"))
                .px(px(5.))
                .pb(px(5.))
                .child(
                    row()
                        .h(px(35.))
                        .flex_shrink_0()
                        .pl(px(8.))
                        .text_size(px(12.))
                        .text_color(self.c("text-2"))
                        .child(tr("navigation.shell")),
                )
                .child(list)
                .child(
                    div()
                        .h(px(1.))
                        .bg(self.c("border-soft"))
                        .mx(px(2.))
                        .mb(px(5.))
                        .flex_shrink_0(),
                )
                .child(self.btn(
                    "shell-settings",
                    "settings",
                    &tr("navigation.shellSettings"),
                    cx,
                    |v, w, cx| {
                        v.dialog(Kind::Settings, w, cx);
                        v.modal.as_mut().unwrap().page = 2;
                    },
                ))
        };
        self.backdrop(cx)
            .pt_0()
            .bg(rgba(0x00000000))
            .child(menu.rounded(px(10.)))
    }
    fn quick_rows(&self, q: &str) -> Vec<QuickRow<'_>> {
        let q = q.to_lowercase();
        let mut rows = Vec::new();
        for group in self
            .servers
            .groups
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(""))
        {
            let members = self
                .servers
                .servers
                .iter()
                .filter(|s| {
                    s.group == group
                        && (q.is_empty()
                            || format!("{} {} {}", s.name, s.destination(), group)
                                .to_lowercase()
                                .contains(&q))
                })
                .collect::<Vec<_>>();
            let profiles: Vec<_> = self
                .buckets
                .iter()
                .filter(|p| {
                    (p.group == group
                        || group.is_empty() && !self.servers.groups.contains(&p.group))
                        && p.matches(&q)
                })
                .collect();
            if profiles.is_empty() && members.is_empty() {
                continue;
            }
            if !self.servers.groups.is_empty() {
                let folded = q.is_empty() && self.quick_folded.contains(group);
                rows.push(QuickRow::Group(
                    group,
                    members.len() + profiles.len(),
                    folded,
                ));
                if folded {
                    continue;
                }
            }
            rows.extend(profiles.into_iter().map(QuickRow::Bucket));
            rows.extend(members.into_iter().map(QuickRow::Server));
        }
        rows
    }
    pub(super) fn quick_matches(&self, q: &str) -> Vec<QuickRow<'_>> {
        self.quick_rows(q)
            .into_iter()
            .filter(|r| !matches!(r, QuickRow::Group(..)))
            .collect()
    }
    pub(crate) fn quick_key(
        &mut self,
        key: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(m) = self
            .modal
            .as_ref()
            .filter(|m| matches!(m.kind, Kind::Quick))
        else {
            return false;
        };
        let q = m.fields[0].1.read(cx).value();
        let offset = usize::from(!q.trim().is_empty());
        let positions = self
            .quick_rows(q.trim())
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (!matches!(r, QuickRow::Group(..))).then_some(i + offset))
            .collect::<Vec<_>>();
        let count = positions.len() + offset;
        if count == 0 {
            return false;
        }
        let page = match key.key.as_str() {
            "up" => (m.page + count - 1) % count,
            "down" => (m.page + 1) % count,
            "enter" => {
                self.modal.as_mut().unwrap().connect_after = key.modifiers.control;
                self.submit(w, cx);
                return true;
            }
            _ => return false,
        };
        let m = self.modal.as_mut().unwrap();
        m.page = page;
        m.scroll.scroll_to_item(if page < offset {
            0
        } else {
            positions[page - offset]
        });
        cx.notify();
        true
    }
    pub(super) fn quick(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        let q = m.fields[0].1.read(cx).value();
        let typed = !q.trim().is_empty();
        let mut list = div()
            .id("matches")
            .max_h(px((self.viewport_height * 0.62 - 86.).max(36.)))
            .track_scroll(&m.scroll)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p(px(7.));
        if typed {
            list = list.child(
                self.btn(
                    "direct",
                    "zap",
                    &format!("{} · {q}", self.tr("Подключиться", "Quick Connect")),
                    cx,
                    |v, w, cx| {
                        v.modal.as_mut().unwrap().page = 0;
                        v.submit(w, cx)
                    },
                )
                .h(px(36.))
                .when(m.page == 0, |r| r.bg(self.c("active"))),
            )
        }
        let mut index = usize::from(typed);
        let muted = self.c("text-2");
        let hover = self.c("hover");
        for entry in self.quick_rows(q.trim()) {
            match entry {
                QuickRow::Group(group, count, folded) => {
                    let key = group.to_string();
                    let name = if group.is_empty() {
                        self.tr("Без группы", "Ungrouped")
                    } else {
                        group
                    };
                    list = list.child(
                        row()
                            .id(SharedString::from(format!("quick-group-{group}")))
                            .h(px(32.))
                            .flex_shrink_0()
                            .px(px(10.))
                            .gap(px(8.))
                            .text_size(px(12.))
                            .rounded(px(7.))
                            .text_color(muted)
                            .child(
                                icon(if folded {
                                    "chevronRight"
                                } else {
                                    "chevronDown"
                                })
                                .size(px(12.))
                                .text_color(muted),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name.to_string()),
                            )
                            .child(count.to_string())
                            .when(!typed, |r| {
                                r.cursor_pointer().hover(move |r| r.bg(hover)).on_click(
                                    cx.listener(move |v, _, _, cx| {
                                        if !v.quick_folded.remove(&key) {
                                            v.quick_folded.insert(key.clone());
                                        }
                                        let last = v.quick_matches("").len().saturating_sub(1);
                                        let m = v.modal.as_mut().unwrap();
                                        m.page = m.page.min(last);
                                        cx.notify();
                                    }),
                                )
                            }),
                    );
                }
                QuickRow::Server(_) | QuickRow::Bucket(_) => {
                    let (name, address, connected) = match entry {
                        QuickRow::Server(server) => (
                            &server.name,
                            server.destination(),
                            self.tabs.iter().any(|t| {
                                t.status == SessionStatus::Connected
                                    && t.server.as_ref().is_some_and(|s| s.id == server.id)
                            }),
                        ),
                        QuickRow::Bucket(p) => (
                            &p.name,
                            p.label(),
                            self.tabs.iter().any(|t| {
                                t.status == SessionStatus::Connected
                                    && t.bucket.as_ref().is_some_and(|b| b.profile.id == p.id)
                            }),
                        ),
                        _ => unreachable!(),
                    };
                    let current = index;
                    index += 1;
                    list =
                        list.child(
                            row()
                                .id(SharedString::from(format!("result{current}")))
                                .h(px(36.))
                                .flex_shrink_0()
                                .rounded(px(7.))
                                .cursor_pointer()
                                .hover(move |r| r.bg(hover))
                                .when(m.page == current, |r| r.bg(self.c("active")))
                                .child(
                                    row()
                                        .w(relative(0.45))
                                        .pl(px(15.))
                                        .gap(px(17.))
                                        .child(
                                            div().size(px(6.)).flex_shrink_0().rounded_full().bg(
                                                self.c(if connected { "green" } else { "text-3" }),
                                            ),
                                        )
                                        .child(div().min_w_0().truncate().child(name.clone())),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .pr(px(10.))
                                        .truncate()
                                        .text_color(muted)
                                        .font_family(self.terminal_font.clone())
                                        .text_size(px(12.))
                                        .child(address),
                                )
                                .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                                    let m = v.modal.as_mut().unwrap();
                                    m.page = current;
                                    m.connect_after = e.modifiers().control;
                                    if !v.double || e.click_count() >= 2 || m.connect_after {
                                        v.submit(w, cx)
                                    }
                                    cx.notify()
                                })),
                        );
                }
            }
        }
        let shortcuts = self.tr(
            "↑ ↓  Выбор     Enter  Открыть     Ctrl+Enter  Новая вкладка     Esc  Закрыть",
            "↑ ↓  Choose     Enter  Open     Ctrl+Enter  New tab     Esc  Close",
        );
        let search = row()
            .h(px(50.))
            .pl(px(14.))
            .border_b_1()
            .border_color(self.c("border-soft"))
            .child(icon("zap"))
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&m.fields[0].1).appearance(false).bordered(false)),
            );
        let footer = row()
            .h(px(34.))
            .px(px(13.))
            .border_t_1()
            .border_color(self.c("border-soft"))
            .text_color(self.c("text-3"))
            .text_size(px(12.))
            .bg(self.c("frame"))
            .child(shortcuts);
        let panel = self
            .panel(580.)
            .overflow_hidden()
            .child(search)
            .child(list)
            .when(!m.error.is_empty(), |r| {
                r.child(
                    div()
                        .px_3()
                        .text_color(self.c("red"))
                        .child(m.error.clone()),
                )
            })
            .child(footer);
        self.backdrop(cx)
            .pt(px(self.viewport_height * 0.12))
            .child(panel)
    }
    fn password_row(&self, m: &Modal, i: usize, lang: &str, cx: &mut Context<Self>) -> Div {
        let mut field = div()
            .flex()
            .flex_col()
            .gap_1()
            .w(px(315.))
            .child(self.secret_control(m, 12 + i, m.forget[i], cx));
        if m.has_secret[i] {
            field = field.child(
                self.btn(
                    "forget",
                    if m.forget[i] { "check" } else { "" },
                    &i18n::tr("editor.forgetPassword", lang),
                    cx,
                    move |v, w, cx| {
                        v.hide_secret(w, cx);
                        let m = v.modal.as_mut().unwrap();
                        m.forget[i] = !m.forget[i];
                        cx.notify()
                    },
                )
                .when(m.forget[i], |r| r.bg(self.c("active"))),
            );
        }
        self.setting(
            &i18n::tr(
                if i == 0 {
                    "editor.password"
                } else {
                    "editor.jumpPassword"
                },
                lang,
            ),
            "",
            field,
        )
    }
    pub(super) fn suggestions(
        &self,
        m: &Modal,
        index: usize,
        values: Vec<String>,
        input: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        if values.is_empty() && index != 4 {
            return input;
        }
        let options = values
            .into_iter()
            .map(|v| {
                let label = if index == 6 {
                    self.core
                        .store
                        .find(&v)
                        .map(|s| format!("{} · {}", s.name, s.host))
                        .unwrap_or_else(|| v.clone())
                } else {
                    v.clone()
                };
                (v, label)
            })
            .collect();
        let value = m.fields[index].1.read(cx).value();
        row()
            .w(px(300.))
            .child(input.flex_1().min_w_0())
            .child(self.dropdown(
                &format!("suggest-{index}"),
                &value,
                300.,
                options,
                cx,
                move |v, value, w, cx| {
                    v.modal.as_ref().unwrap().fields[index]
                        .1
                        .update(cx, |field, cx| field.set_value(value.to_owned(), w, cx))
                },
            ))
    }
    pub(super) fn editor(&self, m: &Modal, s: &Server, cx: &mut Context<Self>) -> Div {
        let tabs = if self.english {
            [
                "General",
                "Sign-in",
                "Connection",
                "Ports",
                "Commands",
                "AI agents",
            ]
        } else {
            [
                "Основное",
                "Вход",
                "Подключение",
                "Порты",
                "Команды",
                "ИИ-агенты",
            ]
        };
        let mut body = div()
            .id(SharedString::from(format!("editor{}", m.page)))
            .track_scroll(&m.scroll)
            .flex_grow()
            .flex_shrink()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll();
        let input = |i: usize| {
            div()
                .w(px(300.))
                .h(px(32.))
                .rounded(px(7.))
                .bg(self.c("input"))
                .border_1()
                .border_color(self.c("control-border"))
                .when(m.focused == Some(i), |d| {
                    d.border_color(self.c("text-3")).shadow(vec![BoxShadow {
                        color: Hsla::from(self.c("text-2")).opacity(0.32),
                        offset: Default::default(),
                        blur_radius: px(0.),
                        spread_radius: px(3.),
                    }])
                })
                .child(
                    Input::new(&m.fields[i].1)
                        .appearance(false)
                        .bordered(false)
                        .small(),
                )
        };
        let lang = if self.english { "en" } else { "ru" };
        let tr = |key: &str| i18n::tr(key, lang);
        let editor = |key: &str| tr(&format!("editor.{key}"));
        let note = |text: String| {
            div()
                .flex_shrink_0()
                .text_size(px(11.5))
                .line_height(px(16.))
                .text_color(self.c("text-2"))
                .child(text)
        };
        match m.page {
            0 => {
                body = body.child(
                    self.setting(
                        &editor("host"),
                        "",
                        row()
                            .w(px(300.))
                            .gap(px(6.))
                            .child(input(1).w(px(208.)))
                            .child(":")
                            .child(input(2).w(px(76.))),
                    ),
                );
                for (i, key) in [(0, "name"), (3, "user"), (4, "group"), (8, "sftpRoot")] {
                    let field = if i == 4 {
                        let mut groups = self.servers.groups.clone();
                        for key in ["group.production", "group.development", "group.personal"] {
                            let name = tr(key);
                            if !groups.contains(&name) {
                                groups.push(name)
                            }
                        }
                        self.suggestions(m, i, groups, input(i), cx)
                    } else {
                        input(i)
                    };
                    body = body.child(self.setting(
                        &editor(key),
                        &editor(&format!("{key}Hint")),
                        field,
                    ))
                }
                body = body.child(self.marker_palette(true, cx))
            }
            1 => {
                let mut choices = row().bg(self.c("hover")).rounded(px(7.)).p(px(2.));
                let mut hint = String::new();
                for (a, key) in [
                    (AuthKind::Auto, "auto"),
                    (AuthKind::Password, "password"),
                    (AuthKind::Key, "key"),
                    (AuthKind::Agent, "agent"),
                ] {
                    if a == s.auth {
                        hint = tr(&format!("auth.{key}.hint"))
                    }
                    choices = choices.child(
                        self.segment(
                            key,
                            &tr(&format!("auth.{key}")),
                            s.auth == a,
                            cx,
                            move |v, _, _| {
                                let m = v.modal.as_mut().unwrap();
                                m.pick = None;
                                if let Kind::Edit(s) = &mut m.kind {
                                    s.auth = a
                                }
                            },
                        )
                        .px(px(11.)),
                    )
                }
                body = body.child(self.setting(&editor("method"), &hint, choices));
                if s.auth == AuthKind::Password {
                    body = body.child(self.password_row(m, 0, lang, cx));
                    if !self.core.secrets.is_available() {
                        body = body
                            .child(note(editor("keychainUnavailable")).text_color(self.c("amber")))
                    }
                } else if matches!(s.auth, AuthKind::Auto | AuthKind::Key) {
                    let path = m.fields[5].1.read(cx).value();
                    let detail = m
                        .keys
                        .iter()
                        .find(|k| k.path == path.as_str())
                        .map(|k| {
                            format!(
                                "{}{}\n{}",
                                k.key_type,
                                if k.encrypted {
                                    format!(" · {}", editor("keyProtected"))
                                } else {
                                    String::new()
                                },
                                k.fingerprint.as_deref().unwrap_or_default()
                            )
                        })
                        .unwrap_or_default();
                    let key = self.suggestions(
                        m,
                        5,
                        m.keys.iter().map(|k| k.path.clone()).collect(),
                        input(5),
                        cx,
                    );
                    body = body.child(
                        self.setting(
                            &editor(if s.auth == AuthKind::Key {
                                "privateKey"
                            } else {
                                "privateKeyOptional"
                            }),
                            &detail,
                            row()
                                .gap(px(6.))
                                .w(px(300.))
                                .child(key.flex_1().min_w_0())
                                .child(
                                    self.btn(
                                        "browse-key",
                                        "folder",
                                        &editor("browse"),
                                        cx,
                                        |v, w, cx| v.browse_field(5, w, cx),
                                    )
                                    .border_1()
                                    .border_color(self.c("control-border")),
                                ),
                        ),
                    );
                }
            }
            2 => {
                if !s.id.is_empty() {
                    let server = s.id.clone();
                    body = body.child(
                        self.btn(
                            "server-notifications",
                            "bell",
                            self.tr("Уведомления терминала", "Terminal notifications"),
                            cx,
                            move |v, w, cx| v.activity_settings(&server, w, cx),
                        )
                        .bg(self.c("elevated"))
                        .mb_2(),
                    );
                }
                let (typed, hint) =
                    server_form::jump_detail(&self.core, &m.fields[6].1.read(cx).value(), lang);
                let choices = self
                    .servers
                    .servers
                    .iter()
                    .filter(|other| other.id != s.id)
                    .map(|other| other.name.clone())
                    .collect();
                body = body.child(self.setting(
                    &editor("jumpHost"),
                    &editor("jumpHint"),
                    self.suggestions(m, 6, choices, input(6), cx),
                ));
                if typed {
                    body = body
                        .child(self.setting(&editor("jumpUser"), "", input(7)))
                        .child(self.password_row(m, 1, lang, cx))
                }
                if !hint.is_empty() {
                    body = body.child(note(hint))
                }
                for (i, key) in [(9, "keepalive"), (10, "timeout")] {
                    body = body.child(self.setting(
                        &editor(key),
                        &editor(&format!("{key}Hint")),
                        input(i).w(px(90.)),
                    ))
                }
                use nexssh_core::model::ResourceMonitoring as Mode;
                let mut modes = row().bg(self.c("hover")).rounded(px(7.)).p(px(2.));
                for (id, mode, label) in [
                    (
                        "monitor-auto",
                        Mode::Auto,
                        self.tr("Автоматически", "Automatic"),
                    ),
                    ("monitor-on", Mode::On, self.tr("Вкл.", "On")),
                    ("monitor-off", Mode::Off, self.tr("Выкл.", "Off")),
                ] {
                    modes = modes.child(self.segment(
                        id,
                        label,
                        s.resource_monitoring == mode,
                        cx,
                        move |v, _, cx| {
                            if let Some(Kind::Edit(server)) = v.modal.as_mut().map(|m| &mut m.kind)
                            {
                                server.resource_monitoring = mode;
                                cx.notify();
                            }
                        },
                    ));
                }
                let hint = match s.resource_monitoring {
                    Mode::Auto => self.tr("Пропускать опрос Linux для интерактивного SSH агента и при обнаружении CLI сетевого устройства.", "Skip Linux probes for interactive AI sessions and detected network CLIs."),
                    Mode::On => self.tr("Запрашивать загрузку Linux в активной вкладке при видимой строке состояния.", "Query Linux metrics for the active tab when the status bar is visible."),
                    Mode::Off => self.tr("Не отправлять команды сбора метрик. Состояние SSH останется видно.", "Skip resource probes. SSH status remains visible."),
                };
                body = body
                    .child(self.setting(
                        self.tr("Мониторинг ресурсов", "Resource monitoring"),
                        hint,
                        modes,
                    ))
                    .child(self.link_settings(true, cx));
            }
            3 => {
                body = body.gap(px(12.)).child(note(editor("forwardingHint")));
                if m.forwards.is_empty() {
                    body = body.child(note(editor("forwardingEmpty")))
                }
                let kinds = [
                    (ForwardKind::Local, "local"),
                    (ForwardKind::Remote, "remote"),
                    (ForwardKind::Dynamic, "dynamic"),
                ];
                for (i, f) in m.forwards.iter().enumerate() {
                    let key = format!("forward-{i}");
                    let label = kinds.iter().find(|(k, _)| *k == f.kind).unwrap().1;
                    let options = kinds
                        .iter()
                        .map(|(_, key)| (key.to_string(), tr(&format!("forward.{key}"))))
                        .collect();
                    let mut line = row()
                        .gap(px(6.))
                        .flex_shrink_0()
                        .child(self.dropdown(
                            &key,
                            label,
                            124.,
                            options,
                            cx,
                            move |v, value, _, _| {
                                v.modal.as_mut().unwrap().forwards[i].kind =
                                    kinds.iter().find(|(_, key)| *key == value).unwrap().0;
                            },
                        ))
                        .child(div().w(px(64.)).child(Input::new(&f.fields[0]).small()));
                    if f.kind == ForwardKind::Dynamic {
                        line = line.child(div().flex_1().child("SOCKS"))
                    } else {
                        line = line
                            .child("→")
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&f.fields[1]).small()),
                            )
                            .child(div().w(px(64.)).child(Input::new(&f.fields[2]).small()))
                    }
                    body = body.child(line.child(self.btn(
                        format!("remove-spec{i}"),
                        "x",
                        "",
                        cx,
                        move |v, _, _| {
                            let m = v.modal.as_mut().unwrap();
                            m.forwards.remove(i);
                            m.pick = None;
                        },
                    )));
                }
                body = body
                    .child(row().child(self.btn(
                        "add-forward",
                        "plus",
                        &editor("addForward"),
                        cx,
                        |v, w, cx| {
                            let m = v.modal.as_mut().unwrap();
                            m.pick = None;
                            m.forwards.push(server_form::Forward::new(None, w, cx))
                        },
                    )))
                    .child(div().h(px(1.)).bg(self.c("border-soft")));
                for (_, key) in kinds {
                    body = body.child(
                        row()
                            .items_start()
                            .gap(px(10.))
                            .flex_shrink_0()
                            .child(
                                note(tr(&format!("forward.{key}")))
                                    .w(px(62.))
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(note(tr(&format!("forward.{key}.hint"))).flex_1()),
                    )
                }
            }
            4 => {
                body = body
                    .gap(px(10.))
                    .child(note(editor("commands")).font_weight(FontWeight::SEMIBOLD))
                    .child(note(editor("commandsHint")))
                    .child(div().relative().child(Input::new(&m.fields[11].1)).when(
                        m.fields[11].1.read(cx).value().is_empty(),
                        |r| {
                            r.child(
                                note(editor("commandsPlaceholder"))
                                    .absolute()
                                    .left(px(10.))
                                    .top(px(6.))
                                    .text_color(self.c("text-3")),
                            )
                        },
                    ))
                    .child(note(editor("commandsNote")))
            }
            _ => {
                let mut modes = row().bg(self.c("hover")).rounded(px(7.)).p(px(2.));
                let mut hint = String::new();
                for (a, key) in [
                    (AgentAccess::Off, "Off"),
                    (AgentAccess::Ask, "Ask"),
                    (AgentAccess::Allow, "Allow"),
                ] {
                    if s.agents == a {
                        hint = editor(&format!("agents{key}.hint"))
                    }
                    modes = modes.child(
                        self.segment(
                            key,
                            &editor(&format!("agents{key}")),
                            s.agents == a,
                            cx,
                            move |v, _, _| {
                                if let Kind::Edit(s) = &mut v.modal.as_mut().unwrap().kind {
                                    s.agents = a
                                }
                            },
                        )
                        .px(px(11.)),
                    )
                }
                body = body
                    .gap(px(12.))
                    .child(self.setting(&editor("agentsAccess"), &hint, modes));
                if s.agents != AgentAccess::Off {
                    body = body
                        .child(self.setting(
                            &editor("interactiveSsh"),
                            &editor("interactiveSshHint"),
                            self.switch("interactive", s.agent_interactive_ssh, cx, |v| {
                                if let Kind::Edit(s) = &mut v.modal.as_mut().unwrap().kind {
                                    s.agent_interactive_ssh = !s.agent_interactive_ssh
                                }
                            }),
                        ))
                        .child(self.setting(
                            self.tr(
                                "Стартовые команды при подключении ИИ",
                                "Startup commands for AI connections",
                            ),
                            self.tr(
                                "Выполнять команды профиля при входе по запросу агента",
                                "Run profile commands when an agent initiates SSH",
                            ),
                            self.switch("agent-startup", self.links.allow_ai_start, cx, |v| {
                                v.links.allow_ai_start = !v.links.allow_ai_start
                            }),
                        ))
                        .when(!self.options.boolean("agentsEnabled"), |el| {
                            el.child(note(editor("agentsDisabled")).text_color(self.c("amber")))
                        })
                }
                if self.extensions.agent_profiles().next().is_some() {
                    body=body.child(self.profile_controls(m,cx));
                }
            }
        }
        let mut footer = row()
            .justify_end()
            .flex_shrink_0()
            .h(px(54.))
            .gap(px(8.))
            .px(px(19.))
            .bg(self.c("frame"))
            .border_t_1()
            .border_color(self.c("border-soft"));
        if !s.id.is_empty() {
            let id = s.id.clone();
            footer = footer
                .child(self.btn("delete", "trash", "", cx, move |v, w, cx| {
                    v.dialog(Kind::Delete(id.clone()), w, cx)
                }))
                .child(div().flex_1())
        }
        footer = footer
            .child(
                self.btn(
                    "cancel",
                    "",
                    self.tr("Отмена", "Cancel"),
                    cx,
                    |v, w, cx| v.dismiss(w, cx),
                )
                .px(px(14.))
                .bg(self.c("elevated"))
                .border_1()
                .border_color(self.c("border")),
            )
            .child(
                self.btn(
                    "save",
                    "",
                    self.tr("Сохранить", "Save"),
                    cx,
                    |v, w, cx| {
                        v.modal.as_mut().unwrap().connect_after = false;
                        v.submit(w, cx)
                    },
                )
                .px(px(14.))
                .bg(self.c("elevated"))
                .border_1()
                .border_color(self.c("border")),
            )
            .child(
                self.btn(
                    "submit",
                    "",
                    self.tr("Сохранить и подключиться", "Save and connect"),
                    cx,
                    |v, w, cx| {
                        v.modal.as_mut().unwrap().connect_after = true;
                        v.submit(w, cx)
                    },
                )
                .px(px(13.))
                .bg(self.c("primary"))
                .text_color(self.c("primary-text")),
            );
        self.backdrop(cx).child(
            self.panel(600.)
                .min_h(px(
                    (if m.page == 0 { 479_f32 } else { 448_f32 }).min(self.viewport_height * 0.8)
                ))
                .max_h(px(self.viewport_height * 0.8))
                .overflow_hidden()
                .child(
                    div()
                        .px(px(19.))
                        .pt(px(19.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .h(px(36.))
                                .child(m.title.clone()),
                        )
                        .child(div().w(px(480.)).child(self.pages(m, &tabs, cx))),
                )
                .child(body.mx(px(19.)).mt(px(20.)).mb(px(20.)))
                .child(
                    div()
                        .absolute()
                        .top(px(106.))
                        .bottom(px(74.))
                        .right(px(3.))
                        .w(px(10.))
                        .child(
                            Scrollbar::vertical(&m.scroll).scrollbar_show(ScrollbarShow::Always),
                        ),
                )
                .when(!m.error.is_empty(), |r| {
                    r.child(
                        div()
                            .px_5()
                            .text_color(self.c("red"))
                            .child(m.error.clone()),
                    )
                })
                .child(footer),
        )
    }
}
pub(super) fn forward_spec(values: &[String]) -> anyhow::Result<ForwardSpec> {
    let mut spec = ForwardSpec {
        kind: match values[0].to_uppercase().as_str() {
            "L" => ForwardKind::Local,
            "R" => ForwardKind::Remote,
            "D" => ForwardKind::Dynamic,
            _ => anyhow::bail!(ui("gpui.enterForward")),
        },
        bind_host: values[1].clone(),
        bind_port: values[2].parse()?,
        target_host: values[3].clone(),
        target_port: if values[4].is_empty() {
            0
        } else {
            values[4].parse()?
        },
    };
    spec.normalize()?;
    Ok(spec)
}

impl Client {
    pub(super) fn server_tab_menu(&self, server: &str, m: &Modal, cx: &mut Context<Self>) -> Div {
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| t.server.as_ref().is_some_and(|s| s.id == server))
            .collect();
        let height = (tabs.len() as f32 * 34. + 76.)
            .min(386.)
            .min((self.viewport_height - 20.).max(96.));
        let at = m.anchor.unwrap_or_default();
        let x = (f32::from(at.x) - 32.).clamp(6., (self.viewport_width - 294.).max(6.));
        let y = (f32::from(at.y) + 6.).clamp(6., (self.viewport_height - height - 8.).max(6.));
        let mut list = div()
            .id("server-tab-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&m.scroll);
        let hover = self.c("hover");
        for (index, t) in tabs.iter().enumerate() {
            let slot = t.slot;
            let active = self.active == Some(t.id);
            let status = match t.status {
                SessionStatus::Connected => self.tr("Подключено", "Connected"),
                SessionStatus::Connecting => self.tr("Подключение", "Connecting"),
                _ if t.link.next.is_some() => self.tr("Повторная попытка", "Retrying"),
                _ if t.pending_target.is_some() => self.tr("Восстановлена", "Restored"),
                _ => self.tr("Отключено", "Disconnected"),
            };
            list = list.child(
                row()
                    .id(("choose-server-tab", index))
                    .gap_2()
                    .px_2()
                    .h(px(34.))
                    .cursor_pointer()
                    .rounded(px(6.))
                    .hover(move |r| r.bg(hover))
                    .when(active, |r| r.bg(self.c("active")))
                    .child(
                        div()
                            .size(px(7.))
                            .rounded_full()
                            .bg(self.dot_color(t, true)),
                    )
                    .child(format!("{} {}", self.tr("Вкладка", "Tab"), index + 1))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(self.c("text-2"))
                            .child(status),
                    )
                    .when_some(self.tab_activity(t.id), |r, b| r.child(b))
                    .when(active, |r| r.child("✓"))
                    .on_click(cx.listener(move |v, _, w, cx| {
                        cx.stop_propagation();
                        v.modal = None;
                        if let Some(id) = v.tabs.iter().find(|t| t.slot == slot).map(|t| t.id) {
                            v.switch_to_server_tab(id, w, cx);
                        }
                        v.next_prompt(w, cx);
                        cx.notify()
                    })),
            );
        }
        let name = tabs.first().map_or_else(
            || self.tr("Вкладки", "Tabs").to_string(),
            |t| t.title.clone(),
        );
        let key = server.to_owned();
        let menu = self
            .panel(288.)
            .h(px(height))
            .absolute()
            .left(px(x))
            .top(px(y))
            .p(px(6.))
            .rounded(px(9.))
            .bg(self.c("elevated"))
            .child(
                div()
                    .h(px(30.))
                    .px_2()
                    .py_1()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(list)
            .child(self.btn(
                "new-server-tab",
                "plus",
                self.tr("Открыть новую вкладку", "Open a new tab"),
                cx,
                move |v, w, cx| {
                    v.modal = None;
                    if let Some(server) = v.core.store.get(&key) {
                        v.connect(Some(server), None, w, cx)
                    }
                    v.next_prompt(w, cx)
                },
            ));
        self.backdrop(cx).pt_0().bg(rgba(0)).child(menu)
    }
}
