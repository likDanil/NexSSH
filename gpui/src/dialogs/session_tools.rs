use super::*;
use gpui_component::{Sizable, tooltip::Tooltip};

impl Client {
    fn find_step(
        &mut self,
        step: i32,
        flag: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(m) = self
            .modal
            .as_mut()
            .filter(|m| matches!(m.kind, Kind::Search))
        else {
            return;
        };
        if let Some(i) = flag {
            m.search_flags[i] = !m.search_flags[i];
        }
        m.fields[0].1.update(cx, |field, cx| field.focus(w, cx));
        self.search(step, cx);
    }
    pub(crate) fn find_key(
        &mut self,
        k: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.modal.as_ref().map(|m| &m.kind), Some(Kind::Search)) {
            return false;
        }
        let key = k.key.as_str();
        if key == "enter" || key == "f3" {
            self.find_step(if k.modifiers.shift { 1 } else { -1 }, None, w, cx);
        } else if k.modifiers.alt
            && !k.modifiers.control
            && let Some(i) = ["c", "w", "r"].iter().position(|v| *v == key)
        {
            self.find_step(0, Some(i), w, cx);
        } else {
            return false;
        }
        true
    }
    pub(super) fn find_bar(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        let lang = if self.english { "en" } else { "ru" };
        let tr = |k| i18n::tr(k, lang);
        let side = if self.sidebar { self.sidebar_width } else { 0. };
        let files = if self.files.is_some() {
            self.files_width
                .min((self.viewport_width - side - 192.).max(260.))
        } else {
            0.
        };
        let width = (self.viewport_width - side - 24.).clamp(310., 475.);
        let left = (self.viewport_width - files - width - 18.).max(side + 12.);
        let status = self
            .current()
            .map(|t| {
                if m.ai_find {
                    t.panel.status.clone()
                } else {
                    t.term.lock().unwrap().find_status()
                }
            })
            .unwrap_or_default();
        let text = if m.fields[0].1.read(cx).value().is_empty() {
            String::new()
        } else if status.invalid {
            tr("find.invalid")
        } else if status.count == 0 {
            tr("find.none")
        } else {
            format!("{} / {}", status.index, status.count)
        };
        let mut bar = row()
            .absolute()
            .left(px(left))
            .top(if m.ai_find {
                px((self.viewport_height - self.commands_height() - 64.).max(46.))
            } else {
                px(48.)
            })
            .w(px(width))
            .h(px(42.))
            .p(px(5.))
            .gap(px(3.))
            .occlude()
            .bg(self.c("bg"))
            .rounded(px(9.))
            .border_1()
            .border_color(self.c("border"))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(Input::new(&m.fields[0].1).small()),
            )
            .child(
                div()
                    .min_w(px(48.))
                    .text_center()
                    .max_w(px((width - 255.).clamp(55., 126.)))
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(self.c(if status.invalid || status.count == 0 {
                        "red"
                    } else {
                        "text-2"
                    }))
                    .child(text),
            );
        for (i, (label, hint)) in [
            ("Aa", "find.caseSensitive"),
            ("ab", "find.wholeWord"),
            (".*", "find.regex"),
        ]
        .into_iter()
        .enumerate()
        {
            let tip = tr(hint);
            bar = bar.child(
                self.btn(format!("find-flag-{i}"), "", label, cx, move |v, w, cx| {
                    v.find_step(0, Some(i), w, cx)
                })
                .w(px(28.))
                .px_0()
                .justify_center()
                .when(m.search_flags[i], |b| {
                    b.bg(self.c("primary")).text_color(self.c("primary-text"))
                })
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
            );
        }
        for (step, icon, hint) in [
            (-1, "arrowUp", "find.previous"),
            (1, "chevronDown", "find.next"),
            (0, "x", "find.close"),
        ] {
            let tip = tr(hint);
            let enabled = step == 0 || status.count > 0;
            bar = bar.child(
                self.btn(hint, icon, "", cx, move |v, w, cx| {
                    if step == 0 {
                        v.dismiss(w, cx)
                    } else if enabled {
                        v.find_step(step, None, w, cx)
                    }
                })
                .when(!enabled, |b| b.opacity(0.35))
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
            );
        }
        self.backdrop(cx).pt_0().bg(rgba(0)).child(bar)
    }
    pub(super) fn forward_panel(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        let mut modes = row().p(px(3.)).rounded(px(8.)).bg(self.c("hover"));
        for (i, key) in ["forward.local", "forward.remote", "forward.dynamic"]
            .into_iter()
            .enumerate()
        {
            let label = i18n::tr(key, if self.english { "en" } else { "ru" });
            modes = modes.child(
                self.segment(key, &label, m.page == i, cx, move |v, _, _| {
                    let m = v.modal.as_mut().unwrap();
                    m.page = i;
                    m.error.clear();
                })
                .flex_grow()
                .justify_center(),
            );
        }
        let hint = [
            self.tr(
                "Локальный порт направляет трафик через SSH к указанному адресу.",
                "Forward a local port through SSH to the destination.",
            ),
            self.tr(
                "Порт на сервере направляет трафик по адресу на стороне этого компьютера.",
                "Forward a server port to a destination on this computer’s network.",
            ),
            self.tr(
                "Локальный SOCKS-прокси направляет трафик через SSH.",
                "Run a local SOCKS proxy through SSH.",
            ),
        ][m.page];
        let field = |i: usize, label: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(self.c("text-2"))
                        .child(label),
                )
                .child(Input::new(&m.fields[i].1))
        };
        let mut body = div()
            .id("live-ports")
            .overflow_y_scroll()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(modes)
            .child(div().text_color(self.c("text-2")).child(hint))
            .child(
                row()
                    .gap_3()
                    .child(field(1, self.tr("Адрес прослушивания", "Bind address")).flex_1())
                    .child(field(2, self.tr("Порт", "Port")).w(px(110.))),
            );
        if m.page != 2 {
            body = body.child(
                row()
                    .gap_3()
                    .child(field(3, self.tr("Целевой хост", "Destination host")).flex_1())
                    .child(field(4, self.tr("Целевой порт", "Target port")).w(px(110.))),
            );
        }
        let mut footer = row().gap_2();
        if let Some(tab) = self.current() {
            if let Some(server) = tab.server.as_ref().and_then(|s| self.core.store.get(&s.id)) {
                footer = footer.child(self.btn(
                    "saved-ports",
                    "settings",
                    self.tr("Правила сервера", "Server rules"),
                    cx,
                    move |v, w, cx| {
                        v.dialog(Kind::Edit(Box::new(server.clone())), w, cx);
                        v.modal.as_mut().unwrap().page = 3;
                        w.focus(&v.focus);
                    },
                ));
            }
            if !tab.forwards.is_empty() {
                body = body.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.tr("Активные пробросы", "Active forwards")),
                );
            }
            for f in &tab.forwards {
                let (id, fid) = (tab.id, f.id);
                body = body.child(
                    row()
                        .flex_shrink_0()
                        .child(div().flex_1().child(f.description.clone()))
                        .child(self.btn(
                            format!("remove{fid}"),
                            "x",
                            self.tr("Остановить", "Stop"),
                            cx,
                            move |v, _, _| {
                                if let Err(e) = v.core.sessions.remove_forward(id, fid) {
                                    v.modal.as_mut().unwrap().error = e.to_string()
                                }
                            },
                        )),
                );
            }
        }
        footer = footer
            .child(div().flex_1())
            .child(self.btn(
                "cancel",
                "",
                self.tr("Отмена", "Cancel"),
                cx,
                |v, w, cx| v.dismiss(w, cx),
            ))
            .child(
                self.btn(
                    "submit",
                    "",
                    self.tr("Запустить", "Start"),
                    cx,
                    |v, w, cx| v.submit(w, cx),
                )
                .bg(self.c("primary"))
                .text_color(self.c("primary-text")),
            );
        self.backdrop(cx).pt_0().items_center().child(
            self.panel(510.)
                .p(px(20.))
                .gap(px(14.))
                .max_h(relative(0.9))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.tr("Проброс портов для сеанса", "Session port forwarding")),
                )
                .child(body)
                .when(!m.error.is_empty(), |r| {
                    r.child(div().text_color(self.c("red")).child(m.error.clone()))
                })
                .child(footer),
        )
    }
}
