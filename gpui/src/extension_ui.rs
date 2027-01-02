use super::*;
use dialogs::Kind;
use gpui::prelude::*;
use layout::row;
use nexssh_extensions::{Block, Dock, Event, Native};

pub(crate) struct Panel {
    pub id: String,
    title: String,
    pub dock: Dock,
    blocks: Vec<Block>,
    input: Entity<InputState>,
    error: Option<String>,
}

impl Client {
    #[cfg(debug_assertions)]
    pub(crate) fn exercise_panel(&mut self, step: usize, w: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke);
        let examples =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../extensions/examples");
        match step {
            0 => {
                self.extensions
                    .install(&examples.join("dashboard.nexext"))
                    .unwrap();
                self.extensions.toggle("nexssh.dashboard").unwrap();
                self.open_extension("nexssh.dashboard", w, cx);
            }
            1 => {
                self.verify_panel();
                self.extensions
                    .install(&examples.join("studio.nexext"))
                    .unwrap();
                self.extensions.toggle("nexssh.studio").unwrap();
                self.tick_extensions(w, cx);
            }
            2 => {
                assert!(self.extension_bus.has_mounts("nexssh.studio"));
                w.on_next_frame(|w, cx| {
                    w.dispatch_keystroke(Keystroke::parse("ctrl-alt-shift-m").unwrap(), cx);
                });
                cx.notify();
            }
            _ => {
                assert_eq!(self.extension_panel.as_ref().unwrap().id, "nexssh.studio");
                self.dispatch_extension("nexssh.studio", "focus", String::new(), w, cx);
            }
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn verify_panel(&self) {
        let panel = self.extension_panel.as_ref().unwrap();
        if panel.id == "nexssh.studio" {
            assert!(
                self.extension_bus
                    .replaces(nexssh_extensions::Slot::Sidebar)
            );
            println!("GPUI_MOUNTS_OK");
        }
        assert!(
            !self.extension_busy && panel.error.is_none() && !panel.blocks.is_empty(),
            "{:?}",
            panel.error
        );
        println!("GPUI_PANEL_OK");
    }
    pub(crate) fn open_extension(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.extension_busy || !self.extensions.enabled(id) {
            return;
        }
        let Some(item) = self.extensions.items().find(|m| m.id == id) else {
            return;
        };
        let Some(dock) = item.dock else { return };
        self.extension_panel = Some(Panel {
            id: id.to_owned(),
            title: item.name.clone(),
            dock,
            blocks: vec![],
            input: cx.new(|cx| InputState::new(w, cx)),
            error: None,
        });
        self.dispatch_extension(id, "open", String::new(), w, cx);
    }
    pub(crate) fn dispatch_extension(
        &mut self,
        owner: &str,
        key: &str,
        input: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.extensions.enabled(owner) {
            return;
        }
        if self.extension_busy {
            let queue = &mut self.extension_bus.interactions;
            if queue.len() < 32 && !key.starts_with("host:") && input.len() <= 4096 {
                queue.push_back((owner.to_owned(), key.to_owned(), input));
            }
            return;
        }
        let id = owner.to_owned();
        let origin = self.active;
        let background = key.starts_with("app:");
        let event = Event {
            app: nexssh_extensions::AppContext {
                active_tab: self.tabs.iter().position(|t| Some(t.id) == self.active),
                session: self
                    .current()
                    .map(|t| format!("{:?}", t.status).to_ascii_lowercase()),
                sidebar: self.sidebar,
                compact: self.compact,
                status_bar: self.show_status,
                font_size: self.font,
                width: self.viewport_width,
                height: self.viewport_height,
                light: self.theme == 0,
                terminal: self.extension_bus.terminal,
                focused: self.extension_bus.focused,
                settings_page: self.extension_bus.page,
                dialog: self.public_dialog_name(),
                server_profile: self.active_agent_profile(owner),
                files_open: self.files.is_some(),
                data: self
                    .extensions
                    .items()
                    .find(|m| m.id == owner && m.permissions.contains("data"))
                    .map(|m| self.ui_snapshot(cx, m.events.contains("files"))),
            },
            action: key.to_owned(),
            input,
            state: String::new(),
            timestamp: chrono::Utc::now().timestamp(),
            english: self.english,
            tabs: self.tabs.len(),
            remote: self.current().is_some_and(|t| t.remote),
        };
        let registry = self.extensions.clone();
        self.extension_busy = true;
        cx.spawn_in(w, async move |this, cx| {
            let target = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { registry.panel(&id, event) })
                .await;
            let _ = this.update_in(cx, |v, w, cx| {
                v.extension_busy = false;
                cx.notify();
                let panel = v.extension_panel.as_mut().filter(|p| p.id == target);
                match result {
                    Ok(_) if !v.extensions.enabled(&target) => return,
                    Ok(mut view) => {
                        let invoke = view
                            .blocks
                            .iter()
                            .position(|b| matches!(b, Block::Invoke(_) | Block::OpenDialog(_)))
                            .map(|i| view.blocks.remove(i));
                        let (mounts, blocks) = view
                            .blocks
                            .into_iter()
                            .partition(|b| matches!(b, Block::Mount(..)));
                        v.extension_bus.apply(target.clone(), mounts);
                        if let Some(panel) = panel {
                            panel.error = None;
                            panel.blocks = blocks;
                            if !background {
                                panel.input.update(cx, |i, cx| i.set_value("", w, cx));
                            }
                        }
                        if let Some(Block::OpenDialog(name)) = &invoke
                            && v.active == origin
                            && v.modal.is_none()
                        {
                            v.ui_click(&target, "dialog_open", name, w, cx);
                        }
                        if let Some(Block::Invoke(action)) = invoke
                            && v.active == origin
                            && v.modal.is_none()
                        {
                            v.ui_click(&target, &action, "", w, cx);
                        }
                    }
                    Err(e) => {
                        if let Some(panel) = panel {
                            panel.error = Some(format!("{e:#}"));
                        }
                        v.extension_result = Some(Err(format!("{target}: {e:#}")));
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn extension_bar(&self, skip: Option<&str>, cx: &mut Context<Self>) -> Option<Div> {
        let mut buttons = row()
            .id("extension-launchers")
            .overflow_x_scroll()
            .min_w_0()
            .flex_1();
        let mut any = false;
        for m in self.extensions.items().filter(|m| {
            Some(m.id.as_str()) != skip && m.dock.is_some() && self.extensions.enabled(&m.id)
        }) {
            any = true;
            let id = m.id.clone();
            let active = self.extension_panel.as_ref().is_some_and(|p| p.id == id);
            buttons = buttons.child(
                self.btn(
                    format!("launch-{id}"),
                    "",
                    m.command.as_deref().unwrap_or(&m.name),
                    cx,
                    move |v, w, cx| {
                        if active {
                            v.extension_panel = None;
                            w.focus(&v.focus)
                        } else {
                            v.open_extension(&id, w, cx)
                        }
                    },
                )
                .when(active, |b| b.bg(self.c("active"))),
            );
        }
        any.then(|| row().mx(px(6.)).mb(px(4.)).flex_shrink_0().child(buttons))
    }
    pub(crate) fn panel_dock(&self) -> Option<Dock> {
        self.extension_panel.as_ref().map(|p| match p.dock {
            Dock::Workspace if self.current().is_some() => Dock::Right,
            dock => dock,
        })
    }
    pub(crate) fn extension_view(&self, cx: &mut Context<Self>) -> Div {
        let panel = self.extension_panel.as_ref().unwrap();
        let mut content = div()
            .id(SharedString::from(format!("panel-{}", panel.id)))
            .overflow_y_scroll()
            .min_h_0()
            .flex_1()
            .p_3()
            .flex()
            .flex_col()
            .gap_2();
        if let Some(error) = &panel.error {
            content = content.child(div().text_color(self.c("red")).child(error.clone()));
        }
        if self.extension_busy {
            content = content.child(self.tr("Выполняется…", "Working…"));
        }
        let mut index = 0;
        for block in &panel.blocks {
            content =
                content.child(self.extension_block(&panel.id, "panel", block, &mut index, cx));
        }
        let container = div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .flex_shrink_0()
            .bg(self.c("surface"))
            .border_1()
            .border_color(self.c("border"))
            .rounded(px(10.))
            .mx(px(5.))
            .child(
                row()
                    .px_2()
                    .justify_between()
                    .flex_shrink_0()
                    .child(div().truncate().child(panel.title.clone()))
                    .child(self.btn("close-extension", "", "×", cx, |v, w, _| {
                        v.extension_panel = None;
                        w.focus(&v.focus)
                    })),
            )
            .child(content);
        match self.panel_dock().unwrap() {
            Dock::Bottom => container
                .h(px((self.viewport_height * 0.36).min(320.)))
                .mb_1(),
            Dock::Workspace => container.flex_1().h_full(),
            _ => container
                .w(px(((self.viewport_width
                    - if self.sidebar { self.sidebar_width } else { 0. })
                    * 0.45)
                    .clamp(170., 340.)))
                .h_full(),
        }
    }

    pub(crate) fn extension_block(
        &self,
        owner: &str,
        scope: &str,
        block: &Block,
        index: &mut usize,
        cx: &mut Context<Self>,
    ) -> Div {
        *index += 1;
        let id = format!("{scope}-{owner}-block-{index}");
        let d = div().min_w_0().flex_shrink_0();
        match block {
            Block::Mount(..) | Block::Invoke(_) | Block::OpenDialog(_) => d,
            Block::Ui(tree) => self.render_tree(owner, &format!("{scope}-{index}"), tree, cx),
            Block::Request(request) => {
                let request = request.clone();
                let owner = owner.to_owned();
                d.child(
                    self.btn(id, "", self.request_label(&request), cx, move |v, w, cx| {
                        v.request_extension(&owner, request.clone(), w, cx)
                    })
                    .w_full()
                    .bg(self.c("active")),
                )
            }
            Block::Heading(t) => d
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(16.))
                .child(t.clone()),
            Block::Text(t) => d.text_color(self.c("text-2")).child(t.clone()),
            Block::Metric(label, value) => d
                .flex()
                .justify_between()
                .child(label.clone())
                .child(div().font_weight(FontWeight::BOLD).child(value.clone())),
            Block::Divider => d.h(px(1.)).bg(self.c("border")),
            Block::Progress(n) => d.h(px(5.)).rounded_full().bg(self.c("hover")).child(
                div()
                    .h_full()
                    .rounded_full()
                    .bg(self.c("green"))
                    .w(relative(*n as f32 / 100.)),
            ),
            Block::Input(label) => d
                .child(label.clone())
                .child(Input::new(&self.extension_panel.as_ref().unwrap().input)),
            Block::Button(label, key) => {
                let key = key.clone();
                let owner = owner.to_owned();
                let in_panel = scope == "panel";
                d.child(
                    self.btn(id, "", label, cx, move |v, w, cx| {
                        let input = v
                            .extension_panel
                            .as_ref()
                            .filter(|p| in_panel && p.id == owner)
                            .map(|p| p.input.read(cx).value().to_string())
                            .unwrap_or_default();
                        v.dispatch_extension(&owner, &key, input, w, cx)
                    })
                    .w_full()
                    .justify_center()
                    .bg(self.c("active")),
                )
            }
            Block::Action(action) => {
                let action = *action;
                d.child(
                    self.btn(id, "", self.native_label(action), cx, move |v, w, cx| {
                        v.panel_native(action, w, cx)
                    })
                    .w_full()
                    .bg(self.c("hover")),
                )
            }
            Block::Row(items) | Block::Column(items) => {
                let horizontal = matches!(block, Block::Row(_));
                let mut group = d.flex().gap_2().when(!horizontal, |d| d.flex_col());
                for item in items {
                    group = group.child(
                        self.extension_block(owner, scope, item, index, cx)
                            .when(horizontal, |d| d.flex_1().flex_shrink()),
                    );
                }
                group
            }
        }
    }
    pub(crate) fn native_label(&self, action: Native) -> &'static str {
        use Native::*;
        match action {
            Sidebar => self.tr("Боковая панель", "Sidebar"),
            Compact => self.tr("Компактный вид", "Compact"),
            Status => self.tr("Строка состояния", "Status bar"),
            Settings => self.tr("Настройки", "Settings"),
            Quick => self.tr("Подключиться", "Connect"),
            Shell => self.tr("Оболочки", "Shells"),
            Activity => self.tr("Уведомления", "Activity"),
            Tabs => self.tr("Вкладки", "Tabs"),
            NextTab => self.tr("Следующая", "Next tab"),
            PreviousTab => self.tr("Предыдущая", "Previous tab"),
            ZoomIn => "A+",
            ZoomOut => "A−",
        }
    }
    pub(crate) fn panel_native(&mut self, action: Native, w: &mut Window, cx: &mut Context<Self>) {
        use Native::*;
        match action {
            Sidebar => self.sidebar = !self.sidebar,
            Compact => {
                self.compact = !self.compact;
                self.compact_search = false;
            }
            Status => self.show_status = !self.show_status,
            Settings => return self.dialog(Kind::Settings, w, cx),
            Quick => return self.dialog(Kind::Quick, w, cx),
            Shell => return self.dialog(Kind::Shell, w, cx),
            Activity => return self.dialog(Kind::Activity, w, cx),
            Tabs => return self.dialog(Kind::Tabs, w, cx),
            NextTab | PreviousTab => {
                let n = self.tabs.len();
                if n > 0 {
                    let i = self
                        .tabs
                        .iter()
                        .position(|t| Some(t.id) == self.active)
                        .unwrap_or(n - 1);
                    let step = if matches!(action, NextTab) { 1 } else { n - 1 };
                    self.select(Some(self.tabs[(i + step) % n].id), w, cx);
                }
                return;
            }
            ZoomIn => self.font = (self.font + 1.).min(28.),
            ZoomOut => self.font = (self.font - 1.).max(9.),
        }
        self.save();
    }
}
