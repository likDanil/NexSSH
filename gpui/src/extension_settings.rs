use super::*;

enum Action {
    Install,
    Toggle(String),
    Remove(String),
    Run(String),
}

impl Client {
    fn extension_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.extension_busy {
            return;
        }
        self.extension_busy = true;
        self.extension_result = None;
        let removed = if let Action::Remove(id) = &action {
            Some(id.clone())
        } else {
            None
        };
        let mut registry = self.extensions.clone();
        let installed = self.tr(
            "Установлено. Включите расширение для использования.",
            "Installed. Enable the extension to use it.",
        );
        cx.spawn(async move |this, cx| {
            let (registry, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = match action {
                        Action::Install => match rfd::AsyncFileDialog::new()
                            .add_filter("NexSSH", &["nexext"])
                            .pick_file()
                            .await
                        {
                            Some(file) => registry
                                .install(file.path())
                                .map(|_| Some(installed.to_owned())),
                            None => Ok(None),
                        },
                        Action::Toggle(id) => registry.toggle(&id).map(|_| None),
                        Action::Remove(id) => registry.remove(&id).map(|_| None),
                        Action::Run(id) => registry
                            .run(&id, chrono::Utc::now().timestamp())
                            .map(|s| Some(format!("{id} · {s}"))),
                    };
                    (registry, result.map_err(|e| format!("{e:#}")).transpose())
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.extensions = registry;
                v.extension_bus.reconcile(&v.extensions);
                if let Some(id) = removed
                    && !v.extensions.items().any(|m| m.id == id)
                {
                    if let Some(map) = v.options.value["agentProfiles"].as_object_mut() {
                        for bindings in map.values_mut() {
                            if let Some(row) = bindings.as_object_mut() {
                                row.remove(&id);
                            }
                        }
                    }
                    v.save();
                }
                v.publish_profiles();
                if v.extension_panel
                    .as_ref()
                    .is_some_and(|p| !v.extensions.enabled(&p.id))
                {
                    v.extension_panel = None;
                }
                v.extension_result = result;
                v.extension_busy = false;
                cx.notify();
            });
        })
        .detach();
    }
}

#[derive(Default)]
pub(crate) struct ExtensionList {
    filter: usize,
    expanded: Option<String>,
    removing: bool,
}

impl Client {
    fn extension_enabled(&self, id: &str) -> bool {
        self.extensions.enabled(id) || self.direct_modules.contains_key(id)
    }

    fn extension_header(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let light = self.theme == 0;
        let tight = width < 490.;
        let mint = rgb(if light { 0x147957 } else { 0x70e2b3 });
        let ink = rgb(if light { 0xffffff } else { 0x0b382d });
        let hover = rgb(if light { 0x0f664a } else { 0x94efcc });
        let mut banner = div()
            .relative()
            .w_full()
            .h(px(156.))
            .flex_shrink_0()
            .rounded(px(16.))
            .overflow_hidden()
            .border_1()
            .border_color(self.c("border"))
            .bg(linear_gradient(
                100.,
                linear_color_stop(self.c("surface"), 0.),
                linear_color_stop(rgb(if light { 0xd6f3eb } else { 0x163e3c }), 1.),
            ));
        if width >= 426. {
            let scale = ((width - 228.) / 318.).min(1.);
            banner = banner.child(
                img("nex/extensions-banner.svg")
                    .absolute()
                    .right(px(if width < 590. { -12. } else { 0. }))
                    .top(px(78. * (1. - scale)))
                    .w(px(318. * scale))
                    .h(px(156. * scale)),
            );
        }
        let button = row()
            .id("ext-install")
            .h(px(34.))
            .px(px(14.))
            .gap(px(7.))
            .rounded(px(8.))
            .bg(mint)
            .text_color(ink)
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .when(!self.extension_busy, |b| {
                b.cursor_pointer().hover(move |b| b.bg(hover))
            })
            .when(self.extension_busy, |b| b.opacity(0.7))
            .child(icon("plus").size(px(16.)).text_color(ink))
            .child(self.tr("Установить .nexext", "Install .nexext"))
            .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                if !v.extension_busy {
                    v.extension_list = Default::default();
                    v.extension_action(Action::Install, cx);
                    cx.notify();
                }
            }));
        banner.child(
            div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .items_start()
                .justify_center()
                .pl(px(if tight { 16. } else { 24. }))
                .child(
                    div()
                        .text_size(px(25.))
                        .line_height(px(32.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.tr("Расширения", "Extensions")),
                )
                .child(
                    div()
                        .mt(px(4.))
                        .mb(px(18.))
                        .text_color(self.c("text-2"))
                        .text_size(px(13.))
                        .child(self.tr(
                            "Темы, команды и панели для NexSSH",
                            "Themes, commands and panels for NexSSH",
                        )),
                )
                .child(button),
        )
    }

    pub(super) fn extension_settings(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let compact = width < 550.;
        let mut body = self
            .settings_stack()
            .gap(px(14.))
            .child(self.extension_header(width, cx));
        let list = &self.extension_list;
        let mut items = self.extensions.items().collect::<Vec<_>>();
        items.sort_by_cached_key(|m| m.name.to_lowercase());
        let total = items.len();
        let enabled = items
            .iter()
            .filter(|m| self.extension_enabled(&m.id))
            .count();
        let counts = [total, enabled, total - enabled];
        let labels = [
            self.tr("Все", "All"),
            self.tr("Включены", "Enabled"),
            self.tr("Выключены", "Disabled"),
        ];
        if total > 0 {
            let mut filters = row()
                .w_full()
                .gap(px(if compact { 12. } else { 22. }))
                .border_b_1()
                .border_color(self.c("border"))
                .flex_shrink_0();
            for i in 0..3 {
                let active = list.filter == i;
                let color = self.c(if active { "text" } else { "text-2" });
                let tint = self.c(if active { "green" } else { "text-2" });
                let hover = self.c("text");
                filters = filters.child(
                    row()
                        .id(("ext-filter", i))
                        .gap(px(6.))
                        .h(px(41.))
                        .cursor_pointer()
                        .text_color(color)
                        .text_size(px(if compact { 12. } else { 13. }))
                        .font_weight(FontWeight::MEDIUM)
                        .border_b_2()
                        .border_color(if active { self.c("green") } else { rgba(0) })
                        .hover(move |s| s.text_color(hover))
                        .child(labels[i])
                        .when(width >= 360. || active, |r| {
                            r.child(
                                row()
                                    .h(px(19.))
                                    .min_w(px(20.))
                                    .px(px(6.))
                                    .justify_center()
                                    .rounded_full()
                                    .bg(Hsla::from(tint).opacity(0.13))
                                    .text_color(tint)
                                    .text_size(px(11.))
                                    .child(counts[i].to_string()),
                            )
                        })
                        .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                            v.extension_list = ExtensionList {
                                filter: i,
                                ..Default::default()
                            };
                            cx.notify();
                        })),
                );
            }
            body = body.child(filters);
        }
        let notice = |error: bool, message: &str| {
            let color = self.c(if error { "red" } else { "green" });
            row()
                .w_full()
                .px_3()
                .py_2()
                .rounded(px(9.))
                .gap_2()
                .bg(Hsla::from(color).opacity(0.10))
                .child(
                    icon(if error { "alert" } else { "check" })
                        .size(px(16.))
                        .flex_shrink_0()
                        .text_color(color),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(13.))
                        .child(message.to_owned()),
                )
        };
        if let Some(result) = &self.extension_result {
            let line = match result {
                Ok(s) => notice(false, s),
                Err(s) => notice(true, s),
            };
            body = body.child(
                line.child(self.btn("close-ext-notice", "x", "", cx, |v, _, _| {
                    v.extension_result = None
                })),
            );
        }
        for warning in &self.extensions.warnings {
            body = body.child(notice(true, warning));
        }
        if counts[list.filter] == 0 {
            let (title, detail) = match (total, list.filter) {
                (0, _) => (
                    self.tr(
                        "Установите первое расширение",
                        "Install your first extension",
                    ),
                    self.tr(
                        "Выберите файл .nexext с темой, командой или панелью.",
                        "Choose a .nexext file containing a theme, command or panel.",
                    ),
                ),
                (_, 1) => (
                    self.tr("Нет включённых расширений", "No enabled extensions"),
                    self.tr(
                        "Откройте «Все», чтобы включить расширение.",
                        "Select All to enable an extension.",
                    ),
                ),
                _ => (
                    self.tr("Все расширения включены", "All extensions enabled"),
                    self.tr(
                        "Здесь появятся отключённые расширения.",
                        "Disabled extensions will appear here.",
                    ),
                ),
            };
            return body.child(
                self.settings_card()
                    .items_center()
                    .py(px(36.))
                    .gap_2()
                    .child(
                        row()
                            .size(px(50.))
                            .justify_center()
                            .rounded(px(15.))
                            .bg(Hsla::from(self.c("green")).opacity(0.12))
                            .child(icon("extensions").size(px(26.)).text_color(self.c("green"))),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(self.c("text-2"))
                            .child(detail),
                    ),
            );
        }
        let mut cards = self.settings_stack().gap(px(10.));
        for m in items {
            let on = self.extension_enabled(&m.id);
            if (list.filter == 1 && !on) || (list.filter == 2 && on) {
                continue;
            }
            cards = cards.child(self.package_card(m, on, width, cx));
        }
        body.child(cards)
    }

    fn package_card(
        &self,
        m: &nexssh_extensions::Manifest,
        on: bool,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = &m.id;
        let open = self.extension_list.expanded.as_ref() == Some(id);
        let native = m.native.is_some();
        let approved = self.extensions.approved(id);
        let narrow = width < 520.;
        let small = width < 415.;
        let (symbol, mode, bright, dark) = if m.native.as_ref().is_some_and(|s| s.stable()) {
            ("layers", "Stable 1", 0x6bd8c3, 0x087b70)
        } else if native {
            ("zap", "Direct 1", 0xf4af77, 0xac571d)
        } else if m.agent.is_some() {
            (
                "layers",
                self.tr("Знания для ИИ", "AI knowledge"),
                0x6bd8c3,
                0x087b70,
            )
        } else if m.dock.is_some() {
            (
                "tiles",
                self.tr("Панель WASM", "WASM panel"),
                0x95b6ff,
                0x375fba,
            )
        } else if m.command.is_some() {
            (
                "terminal",
                self.tr("Команда WASM", "WASM command"),
                0x73dcb1,
                0x147957,
            )
        } else {
            ("theme", self.tr("Тема", "Theme"), 0xc4a1ff, 0x8246bf)
        };
        let accent = rgb(if self.theme == 0 { dark } else { bright });
        let mut card = self
            .settings_card()
            .px(px(if narrow { 12. } else { 16. }))
            .when(open, |d| d.border_color(Hsla::from(accent).opacity(0.55)));
        let mut meta = row()
            .min_w_0()
            .gap(px(7.))
            .text_size(px(12.))
            .text_color(self.c("text-2"))
            .child(mode);
        if native {
            let warning = self.c("amber");
            meta = meta.child(
                row()
                    .gap(px(4.))
                    .text_color(warning)
                    .child(icon("shield").size(px(13.)).text_color(warning))
                    .when(!small, |b| b.child(self.tr("Полный доступ", "Full access"))),
            );
        } else if !narrow {
            meta = meta
                .child("·")
                .child(div().min_w_0().truncate().child(id.clone()));
        }
        let expand = id.clone();
        let title = row()
            .id(SharedString::from(format!("ext-heading-{id}")))
            .flex_1()
            .min_w_0()
            .gap(px(if small { 8. } else { 13. }))
            .cursor_pointer()
            .child(
                row()
                    .size(px(if small { 34. } else { 42. }))
                    .flex_shrink_0()
                    .rounded(px(11.))
                    .justify_center()
                    .bg(Hsla::from(accent).opacity(0.13))
                    .child(icon(symbol).size(px(22.)).text_color(accent)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        row()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(m.name.clone()),
                            )
                            .when(!small, |r| {
                                r.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(11.))
                                        .text_color(self.c("text-2"))
                                        .child(format!("v{}", m.version)),
                                )
                            }),
                    )
                    .child(meta),
            )
            .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                v.expand_package(&expand);
                cx.notify();
            }));
        let mut header = row()
            .py(px(15.))
            .gap(px(if narrow { 8. } else { 15. }))
            .child(title);
        if on && m.command.is_some() {
            let run = id.clone();
            let panel = m.dock.is_some();
            let label = if narrow {
                ""
            } else if panel {
                self.tr("Открыть", "Open")
            } else {
                self.tr("Запустить", "Run")
            };
            header = header.child(
                self.btn(
                    format!("ext-run-{id}"),
                    if panel { "external" } else { "play" },
                    label,
                    cx,
                    move |v, w, cx| {
                        if v.extension_busy {
                            return;
                        }
                        if panel {
                            v.dismiss(w, cx);
                            v.open_extension(&run, w, cx)
                        } else {
                            v.extension_action(Action::Run(run.clone()), cx)
                        }
                    },
                )
                .bg(self.c("hover"))
                .text_size(px(12.))
                .when(self.extension_busy, |b| b.opacity(0.5)),
            );
        }
        let toggle = id.clone();
        let active = on || approved;
        let color = self.c(if approved && !on {
            "amber"
        } else if on {
            "green"
        } else {
            "active"
        });
        header = header.child(
            row()
                .id(SharedString::from(format!("ext-toggle-{id}")))
                .w(px(36.))
                .h(px(21.))
                .rounded_full()
                .p(px(2.5))
                .flex_shrink_0()
                .bg(color)
                .when(active, |r| r.justify_end())
                .when(self.extension_busy, |r| r.opacity(0.5))
                .when(!self.extension_busy, |r| r.cursor_pointer())
                .child(
                    div()
                        .size(px(16.))
                        .rounded_full()
                        .bg(if active || self.theme == 0 {
                            rgb(0xffffff)
                        } else {
                            self.c("text-2")
                        }),
                )
                .on_click(cx.listener(move |v, _: &ClickEvent, w, cx| {
                    if v.extension_busy {
                        return;
                    }
                    v.extension_result = None;
                    if native {
                        v.toggle_direct(&toggle, w, cx)
                    } else {
                        v.extension_action(Action::Toggle(toggle.clone()), cx)
                    }
                    cx.notify();
                })),
        );
        let expand = id.clone();
        header = header.child(self.btn(
            format!("ext-info-{id}"),
            if open { "chevronUp" } else { "chevronDown" },
            "",
            cx,
            move |v, _, _| v.expand_package(&expand),
        ));
        card = card.child(header);
        if !open {
            return card;
        }
        let mut detail = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .border_t_1()
            .border_color(self.c("border-soft"))
            .py(px(14.))
            .text_size(px(12.));
        let line = |label: &str, value: String| {
            row()
                .gap(px(10.))
                .child(
                    div()
                        .w(px(if small { 92. } else { 130. }))
                        .flex_shrink_0()
                        .text_color(self.c("text-2"))
                        .child(label.to_owned()),
                )
                .child(div().min_w_0().flex_1().child(value))
        };
        detail = detail.child(line(
            self.tr("Пакет", "Package"),
            format!("{id}  ·  v{}  ·  API {}", m.version, m.api),
        ));
        detail = detail.child(line(
            self.tr("Состояние", "Status"),
            if on && approved {
                self.tr("Включено · автозапуск", "Enabled · starts automatically")
            } else if on {
                self.tr("Включено", "Enabled")
            } else if approved {
                self.tr("Автозапуск приостановлен", "Autostart suspended")
            } else {
                self.tr("Выключено", "Disabled")
            }
            .to_owned(),
        ));
        if let Some(agent) = &m.agent {
            detail = detail
                .child(line(
                    self.tr("Профиль ИИ", "AI profile"),
                    agent.title.clone(),
                ))
                .child(line(
                    self.tr("Материалы", "Documents"),
                    agent.documents.len().to_string(),
                ))
                .child(line(
                    self.tr("Инструменты SSH", "SSH tools"),
                    agent.tools.len().to_string(),
                ));
        }
        if let Some(command) = &m.command {
            detail = detail.child(line(self.tr("Команда", "Command"), command.clone()));
        }
        if let Some(shortcut) = &m.shortcut {
            detail = detail.child(line(
                self.tr("Сочетание", "Shortcut"),
                shortcut.replace('-', " + ").to_uppercase(),
            ));
        }
        for (label, values) in [
            (self.tr("Разрешения", "Permissions"), &m.permissions),
            (self.tr("События", "Events"), &m.events),
        ] {
            if !values.is_empty() {
                let names = values
                    .iter()
                    .map(|s| match s.as_str() {
                        "agents" => self.tr("Профиль знаний для ИИ", "AI knowledge profile"),
                        "canvas" => self.tr(
                            "Отрисовка и ввод в виджетах",
                            "Custom drawing and widget input",
                        ),
                        "ui" => self.tr("Интерфейс", "Interface"),
                        "settings" => self.tr("Настройки", "Settings"),
                        "files" => self.tr("Панель файлов", "Files panel"),
                        "terminal" => self.tr("Терминал", "Terminal"),
                        "focus" => self.tr("Фокус окна", "Window focus"),
                        "data" => self.tr("Данные профилей", "Profile data"),
                        "shortcut" => self.tr("Сочетание клавиш", "Shortcut"),
                        "read_file" => self.tr("Чтение файлов", "Read files"),
                        "save_file" => self.tr("Запись файлов", "Write files"),
                        "ssh" => "SSH",
                        "https" => "HTTPS",
                        "tabs" => self.tr("Вкладки", "Tabs"),
                        "startup" => self.tr("Запуск", "Startup"),
                        "layout" => self.tr("Вид окна", "Layout"),
                        "session" => self.tr("Сеанс", "Session"),
                        _ => s.as_str(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                detail = detail.child(line(label, names));
            }
        }
        if native {
            detail=detail.child(div().text_color(self.c("amber")).line_height(px(18.)).child(self.tr(
                "DLL имеет полный доступ к данным NexSSH. Чтобы полностью выгрузить её после отключения, перезапустите приложение.",
                "This DLL has full access to NexSSH data. Restart the app after disabling it to fully unload the DLL.")));
        }
        let remove = id.clone();
        let confirming = self.extension_list.removing;
        if confirming {
            detail = detail.child(div().text_color(self.c("red")).child(self.tr(
                "Удалить расширение и его данные?",
                "Uninstall this extension and delete its data?",
            )));
        }
        let mut actions = row().gap_2();
        if confirming {
            actions = actions.child(
                self.btn(
                    "ext-cancel",
                    "",
                    self.tr("Отмена", "Cancel"),
                    cx,
                    |v, _, _| v.extension_list.removing = false,
                )
                .bg(self.c("hover")),
            );
        }
        actions = actions.child(
            self.btn(
                format!("ext-remove-{id}"),
                "trash",
                self.tr("Удалить", "Uninstall"),
                cx,
                move |v, w, cx| {
                    if v.extension_busy {
                        return;
                    }
                    if !confirming {
                        v.extension_list.removing = true;
                        return;
                    }
                    if native && v.extensions.approved(&remove) {
                        v.toggle_direct(&remove, w, cx);
                        if v.extensions.approved(&remove) {
                            return;
                        }
                    }
                    v.extension_list.expanded = None;
                    v.extension_list.removing = false;
                    v.extension_action(Action::Remove(remove.clone()), cx);
                },
            )
            .text_color(self.c("red"))
            .bg(Hsla::from(self.c("red")).opacity(0.09)),
        );
        card.child(detail.child(actions))
    }

    fn expand_package(&mut self, id: &str) {
        self.extension_list.removing = false;
        self.extension_list.expanded =
            (self.extension_list.expanded.as_deref() != Some(id)).then(|| id.to_owned());
    }
}
