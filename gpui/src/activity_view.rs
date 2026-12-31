use super::*;
use crate::layout::row;
use gpui_component::{
    Sizable,
    scroll::{Scrollbar, ScrollbarShow},
    tooltip::Tooltip,
};
impl Client {
    fn event_color(&self, level: i32) -> Rgba {
        match level {
            5 => self.c("amber"),
            4 => self.c("red"),
            3 => rgb(if self.theme == 0 { 0x1967aa } else { 0x73bcff }),
            2 => self.c("green"),
            _ => self.c("text-2"),
        }
    }
    pub(crate) fn bell(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let n = self.hub.waiting_count;
        let hover = self.c("hover");
        let label = self.tr("Активность", "Activity");
        row()
            .id("activity-bell")
            .relative()
            .cursor_pointer()
            .rounded(px(6.))
            .flex_shrink_0()
            .size(px(28.))
            .justify_center()
            .hover(move |e| e.bg(hover))
            .child(icon("bell").size(px(18.)).text_color(self.c(if n > 0 {
                "amber"
            } else {
                "text-2"
            })))
            .when(n > 0, |r| {
                r.child(
                    row()
                        .absolute()
                        .left(px(15.))
                        .top(px(-2.))
                        .min_w(px(15.))
                        .h(px(15.))
                        .px(px(2.))
                        .rounded_full()
                        .justify_center()
                        .text_size(px(10.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(self.c("bg"))
                        .bg(self.c("amber"))
                        .child(if n > 99 { "99+".into() } else { n.to_string() }),
                )
            })
            .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
            .on_click(cx.listener(|v, _, w, cx| v.hub_action("center", "", w, cx)))
    }
    pub(crate) fn tab_badge(&self, id: u64, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.badge(self.hub.signal(id), format!("tab:{id}"), false, cx)
    }
    pub(crate) fn server_badge(
        &self,
        server: &str,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let s = self.hub.combine(
            self.tabs
                .iter()
                .filter(|t| t.server.as_ref().is_some_and(|s| s.id == server))
                .map(|t| self.hub.signal(t.id)),
        );
        self.badge(s, server.into(), true, cx)
    }
    fn badge(
        &self,
        s: Signal,
        key: String,
        group: bool,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if s.level == 0 && !s.input {
            return None;
        }
        let ink = self.event_color(s.level);
        let value = key.clone();
        let label = if s.count.max(s.pending) > 1 {
            format!("AI {}", s.count.max(s.pending))
        } else {
            match s.level {
                2 => "AI ✓",
                4 => "AI !",
                _ => "AI",
            }
            .into()
        };
        Some(
            row()
                .id(SharedString::from(format!("badge-{group}-{key}")))
                .flex_shrink_0()
                .mx(px(3.))
                .gap(px(3.))
                .cursor_pointer()
                .when(s.input, |r| {
                    r.child(icon("terminal").size(px(15.)).text_color(self.c("amber")))
                })
                .when(s.level > 0, |r| {
                    r.child(
                        row()
                            .h(px(18.))
                            .px(px(5.))
                            .rounded(px(5.))
                            .gap(px(2.))
                            .text_color(ink)
                            .bg(Rgba { a: 0.13, ..ink })
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label)
                            .when(s.key, |r| {
                                r.child(icon("key").size(px(12.)).text_color(ink))
                            }),
                    )
                })
                .tooltip(move |w, cx| Tooltip::new(s.tip.clone()).build(w, cx))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        v.hub_action(if group { "grants" } else { "agent-menu" }, &value, w, cx);
                        if !group && let Some(m) = v.modal.as_mut() {
                            m.anchor = Some(e.position);
                        }
                    }),
                )
                .on_click(cx.listener(move |v, _, w, cx| {
                    cx.stop_propagation();
                    v.hub_action(if group { "activity" } else { "tab" }, &key, w, cx)
                })),
        )
    }
    pub(crate) fn command_header(&self, cx: &mut Context<Self>) -> Div {
        let stop = self.hub.stop.clone();
        row()
            .child(self.btn(
                "commands",
                if self.commands_collapsed {
                    "chevronRight"
                } else {
                    "chevronDown"
                },
                self.tr("Команды ИИ", "AI commands"),
                cx,
                |v, _, _| v.commands_collapsed = !v.commands_collapsed,
            ))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(self.c("text-2"))
                    .child(self.hub.header.clone()),
            )
            .when(!stop.is_empty(), |r| {
                r.child(
                    self.btn(
                        "stop-command",
                        "",
                        self.tr("■  Остановить", "■  Stop"),
                        cx,
                        move |v, w, cx| v.hub_action("stop", &stop, w, cx),
                    )
                    .text_color(self.c("red")),
                )
            })
            .child(self.btn("find-command", "search", "", cx, |v, w, cx| {
                v.start_find_ai(w, cx)
            }))
            .child(
                self.btn("hide-commands", "x", "", cx, |v, w, _| {
                    v.integration.hidden = true;
                    w.focus(&v.focus)
                })
                .mr(px(6.)),
            )
    }
    fn action_button(
        &self,
        op: &'static str,
        label: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.btn(
            format!("activity-{op}"),
            if op == "back" && label.is_empty() {
                "x"
            } else {
                ""
            },
            label,
            cx,
            move |v, w, cx| v.hub_action(op, "", w, cx),
        )
    }
    fn rule_form(&self, cx: &mut Context<Self>) -> Div {
        let h = &self.hub;
        let r = !self.english;
        let caption = |label: &'static str| div().font_weight(FontWeight::SEMIBOLD).child(label);
        let input = |i: usize| div().w_full().child(Input::new(&h.fields[i]));
        let mut modes = row().w_full().p(px(3.)).rounded(px(8.)).bg(self.c("hover"));
        let kinds = if r {
            [
                "Содержит",
                "Начинается с",
                "Заканчивается на",
                "Равно",
                "Рег. выражение",
            ]
        } else {
            ["Contains", "Starts with", "Ends with", "Equals", "Regex"]
        };
        for (i, label) in kinds.into_iter().enumerate() {
            modes = modes.child(
                self.segment(
                    &format!("rule-mode-{i}"),
                    label,
                    h.draft.kind == i as u8,
                    cx,
                    move |v, _, _| {
                        v.hub.draft.kind = i as u8;
                        v.hub.message.clear();
                        v.hub.confirming_delete = false;
                    },
                )
                .text_size(px(12.5))
                .flex_grow()
                .justify_center(),
            );
        }
        let options = row()
            .gap(px(30.))
            .py(px(6.))
            .child(
                row()
                    .gap_2()
                    .child(self.switch("rule-case", h.draft.case, cx, |v| {
                        v.hub.draft.case = !v.hub.draft.case;
                        v.hub.message.clear();
                        v.hub.confirming_delete = false;
                    }))
                    .child(tr(r, "Учитывать регистр", "Case sensitive")),
            )
            .child(
                row()
                    .gap_2()
                    .child(self.switch("rule-screen", h.draft.screen, cx, |v| {
                        v.hub.draft.screen = !v.hub.draft.screen;
                        v.hub.message.clear();
                        v.hub.confirming_delete = false;
                    }))
                    .child(tr(r, "Искать по всему экрану", "Search entire screen")),
            );
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(7.))
            .pt_1()
            .child(caption(tr(r, "Название", "Name")))
            .child(input(0))
            .child(caption(tr(r, "Условие совпадения", "Match condition")).mt_1())
            .child(modes)
            .child(input(1))
            .child(options)
            .child(
                div()
                    .border_t_1()
                    .border_color(self.c("border"))
                    .pt(px(12.))
                    .child(caption(tr(r, "Проверка на примере", "Test a sample"))),
            )
            .child(
                row()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(input(2)))
                    .child(
                        self.action_button("test", tr(r, "Проверить", "Test"), cx)
                            .bg(self.c("elevated"))
                            .border_1()
                            .border_color(self.c("border")),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(self.c("text-2"))
                    .child(tr(
                        r,
                        "Пример проверяется локально и не сохраняется.",
                        "Your sample is tested locally and never saved.",
                    )),
            )
    }
    pub(crate) fn activity_view(&self, cx: &mut Context<Self>) -> Div {
        let h = &self.hub;
        let page = h.page.as_str();
        let (title, rows) = self.event_rows(page);
        let r = !self.english;
        let center = page == "center";
        if page == "actions"
            && let Some(p) = self.modal.as_ref().and_then(|m| m.anchor)
        {
            let mut menu = div()
                .absolute()
                .occlude()
                .left(px(f32::from(p.x).clamp(8., self.viewport_width - 320.)))
                .top(px(if f32::from(p.y) < 40. {
                    40.
                } else {
                    f32::from(p.y).min(self.viewport_height - 220.)
                }))
                .w(px(310.))
                .p_2()
                .rounded(px(10.))
                .shadow_lg()
                .bg(self.c("bg"))
                .border_1()
                .border_color(self.c("border"))
                .child(
                    row()
                        .gap_2()
                        .px_2()
                        .h(px(32.))
                        .child(icon("terminal"))
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        ),
                );
            let mut actions = div()
                .id("session-agent-actions")
                .max_h(px(164.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1();
            for (i, item) in rows.into_iter().enumerate() {
                let id = item.id;
                let view = id.starts_with("view:");
                let stop = id.starts_with("stop:");
                let tip = item.title.clone();
                actions = actions.child(
                    self.btn(
                        format!("session-agent-{i}"),
                        if view {
                            "terminal"
                        } else if stop {
                            "power"
                        } else {
                            "shield"
                        },
                        &item.title,
                        cx,
                        move |v, w, cx| v.hub_action("choose", &id, w, cx),
                    )
                    .w_full()
                    .when(stop, |b| b.text_color(self.c("red")))
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
                );
            }
            menu = menu.child(actions);
            return div()
                .absolute()
                .inset_0()
                .occlude()
                .child(div().absolute().inset_0().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, _, w, cx| v.close_activity(w, cx)),
                ))
                .child(menu);
        }
        let mut panel = div()
            .occlude()
            .flex()
            .flex_col()
            .min_h(px(152.))
            .max_h(px(self.viewport_height - 70.))
            .max_w(relative(0.96))
            .w(px(match page {
                "center" => 454.,
                "actions" => 404.,
                "edit" | "rules" => 620.,
                _ => 584.,
            }))
            .p(px(16.))
            .gap(px(8.))
            .rounded(px(12.))
            .shadow_lg()
            .bg(self.c("bg"))
            .border_1()
            .border_color(self.c("control-border"))
            .child(
                row()
                    .flex_shrink_0()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when(center, |b| {
                        b.child(self.action_button("settings", tr(r, "Настроить", "Settings"), cx))
                    })
                    .child(self.action_button("back", "", cx)),
            );
        if page == "rules" {
            panel = panel.child(
                row()
                    .gap_2()
                    .flex_shrink_0()
                    .child(icon("search"))
                    .child(div().flex_1().child(Input::new(&h.fields[0]).small())),
            )
        }
        if page == "edit" {
            panel = panel.child(
                div()
                    .id("edit-rule-body")
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.rule_form(cx)),
            )
        }
        if !h.message.is_empty() {
            panel = panel.child(
                div()
                    .flex_shrink_0()
                    .text_color(self.c(if h.message == tr(r, "Совпадение", "Match") {
                        "green"
                    } else {
                        "amber"
                    }))
                    .child(h.message.clone()),
            )
        }
        let mut list = div()
            .id("activity-rows")
            .track_scroll(&h.scroll)
            .overflow_y_scroll()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .pr(px(6.));
        for (i, item) in rows.into_iter().enumerate() {
            let key = item.id.clone();
            let more = key.clone();
            let stop = key.clone();
            let hover = self.c("hover");
            let muted = self.c("text-2");
            list = list.child(
                row()
                    .id(SharedString::from(format!("activity-row-{i}")))
                    .flex_shrink_0()
                    .gap(px(8.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .h(px(if !item.detail.is_empty() {
                        55.
                    } else if item.section {
                        32.
                    } else {
                        38.
                    }))
                    .when(!item.section, |b| {
                        b.cursor_pointer().hover(move |s| s.bg(hover)).on_click(
                            cx.listener(move |v, _, w, cx| v.hub_action("choose", &key, w, cx)),
                        )
                    })
                    .when(item.level > 0, |b| {
                        b.child(
                            div()
                                .size(px(8.))
                                .rounded_full()
                                .bg(self.event_color(item.level)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .when(item.section, |b| b.text_color(muted).text_size(px(12.)))
                                    .when(item.section || !item.detail.is_empty(), |b| {
                                        b.font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .child(item.title),
                            )
                            .when(!item.detail.is_empty(), |b| {
                                b.child(
                                    div()
                                        .truncate()
                                        .text_color(muted)
                                        .text_size(px(12.))
                                        .child(item.detail),
                                )
                            }),
                    )
                    .when(!item.value.is_empty(), |b| {
                        b.child(
                            div()
                                .text_size(px(12.))
                                .text_color(if item.level == 5 {
                                    self.c("amber")
                                } else {
                                    muted
                                })
                                .child(item.value),
                        )
                    })
                    .when(page == "rules" && item.more, |b| {
                        let id = more.trim_start_matches("rule:").to_owned();
                        let copy = format!("copy:{id}");
                        let own = h.config.profile(&h.scope).rules.iter().any(|v| v.id == id);
                        b.when(own, |b| {
                            b.child(self.btn(
                                format!("edit-{i}"),
                                "edit",
                                "",
                                cx,
                                move |v, w, cx| {
                                    v.hub_action("choose", &format!("edit:{id}"), w, cx)
                                },
                            ))
                        })
                        .child(
                            self.btn(
                                format!("copy-{i}"),
                                "copy",
                                tr(r, "Копировать", "Duplicate"),
                                cx,
                                move |v, w, cx| v.hub_action("choose", &copy, w, cx),
                            )
                            .text_size(px(12.))
                            .bg(self.c("elevated")),
                        )
                    })
                    .when(item.switcher && !item.section, |b| {
                        b.child(
                            row()
                                .w(px(34.))
                                .h(px(20.))
                                .rounded_full()
                                .px(px(2.))
                                .bg(self.c(if item.checked {
                                    "green"
                                } else {
                                    "control-border"
                                }))
                                .when(item.checked, |s| s.justify_end())
                                .child(div().size(px(16.)).rounded_full().bg(self.c("frame"))),
                        )
                    })
                    .when(item.stop, |b| {
                        b.child(
                            self.btn(format!("stop-{i}"), "", "■", cx, move |v, w, cx| {
                                v.hub_action("stop", &stop, w, cx)
                            })
                            .text_color(self.c("red")),
                        )
                    })
                    .when(item.more && page != "rules", |b| {
                        b.child(
                            self.btn(format!("more-{i}"), "more", "", cx, move |v, w, cx| {
                                v.hub_action("more", &more, w, cx)
                            }),
                        )
                    }),
            );
        }
        if page != "edit" {
            panel = panel.child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(list)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .w(px(7.))
                            .child(
                                Scrollbar::vertical(&h.scroll)
                                    .scrollbar_show(ScrollbarShow::Scrolling),
                            ),
                    ),
            )
        }
        let footer = row().flex_shrink_0().justify_end().gap_2();
        panel = match page {
            "rules" => panel.child(
                footer
                    .child(self.action_button(
                        "reset",
                        tr(r, "Сбросить исключения", "Reset exclusions"),
                        cx,
                    ))
                    .child(
                        self.action_button("add", tr(r, "Добавить шаблон", "Add pattern"), cx)
                            .bg(self.c("active")),
                    ),
            ),
            "edit" => panel.child(
                footer
                    .mt_1()
                    .when(!h.draft.id.is_empty(), |b| {
                        let id = format!("delete:{}", h.draft.id);
                        b.child(
                            self.btn(
                                "delete-rule",
                                "trash",
                                if h.confirming_delete {
                                    tr(r, "Подтвердить удаление", "Confirm deletion")
                                } else {
                                    tr(r, "Удалить", "Delete")
                                },
                                cx,
                                move |v, w, cx| {
                                    if v.hub.confirming_delete {
                                        v.hub_action("choose", &id, w, cx)
                                    } else {
                                        v.hub.confirming_delete = true;
                                    }
                                },
                            )
                            .text_color(self.c("red")),
                        )
                    })
                    .child(div().flex_1())
                    .child(self.btn(
                        "cancel-rule",
                        "",
                        tr(r, "Отмена", "Cancel"),
                        cx,
                        |v, w, cx| v.hub_action("back", "", w, cx),
                    ))
                    .child(
                        self.action_button(
                            "save",
                            if h.draft.id.is_empty() {
                                tr(r, "Создать шаблон", "Create rule")
                            } else {
                                tr(r, "Сохранить", "Save")
                            },
                            cx,
                        )
                        .bg(self.c("primary"))
                        .text_color(self.c("primary-text"))
                        .px(px(15.)),
                    ),
            ),
            "close" => panel.child(
                footer
                    .child(self.action_button("back", tr(r, "Отмена", "Cancel"), cx))
                    .child(
                        self.action_button("confirm-close", tr(r, "Закрыть", "Close"), cx)
                            .text_color(self.c("red")),
                    ),
            ),
            _ => panel,
        };
        let overlay = div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000080))
            .flex()
            .when(center, |b| {
                b.items_start().pt(px(42.)).pl(px(if self.sidebar {
                    (self.sidebar_width - 100.).max(10.)
                } else {
                    10.
                }))
            })
            .when(!center, |b| b.items_center().justify_center())
            .child(div().absolute().inset_0().on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, w, cx| v.close_activity(w, cx)),
            ))
            .child(panel);
        if let Some(parent) = &h.parent
            && matches!(parent.kind, Kind::Settings)
        {
            return div()
                .absolute()
                .inset_0()
                .child(self.preferences(parent, cx))
                .child(overlay);
        }
        overlay
    }
}

impl Client {
    pub(crate) fn notification_preferences(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        let r = !self.english;
        let c = &self.hub.config;
        let scope = &m.notification_scope;
        let mut groups = self.settings_stack();
        let mut body = self.settings_card();
        if !self.servers.servers.is_empty() {
            let mut scopes = vec![(
                String::new(),
                tr(r, "Общие настройки", "Global settings").to_string(),
            )];
            scopes.extend(
                self.servers
                    .servers
                    .iter()
                    .map(|s| (s.id.clone(), s.name.clone())),
            );
            body = body.child(self.setting(
                tr(r, "Область действия", "Scope"),
                "",
                self.dropdown("notice-scope", scope, 240., scopes, cx, |v, scope, _, _| {
                    let m = v.modal.as_mut().unwrap();
                    m.notification_scope = scope.to_owned();
                    m.scroll = ScrollHandle::new();
                }),
            ));
        }
        let target = scope.clone();
        let rules_button = self
            .btn(
                "notice-rules",
                "settings",
                tr(r, "Шаблоны и исключения", "Rules and exclusions"),
                cx,
                move |v, w, cx| v.notification_rules(&target, w, cx),
            )
            .bg(self.c("elevated"))
            .border_1()
            .border_color(self.c("control-border"));
        if !scope.is_empty() {
            let mode = c.profiles.get(scope).map_or(0, |p| p.mode);
            let choices = [
                tr(r, "Как в общих настройках", "Use global settings"),
                tr(r, "Отключить", "Disabled"),
                tr(r, "Индивидуальные настройки", "Custom settings"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, name)| (i.to_string(), name.to_string()))
            .collect();
            let id = scope.clone();
            return body
                .child(self.setting(
                    tr(r, "Распознавание запросов", "Prompt recognition"),
                    "",
                    self.dropdown(
                        "notice-mode",
                        &mode.to_string(),
                        240.,
                        choices,
                        cx,
                        move |v, value, _, _| {
                            if let Ok(mode) = value.parse() {
                                v.hub.config.edit(&id).mode = mode;
                                v.save_config()
                            }
                        },
                    ),
                ))
                .when(mode == 2, |b| {
                    b.child(row().py(px(12.)).child(rules_button))
                });
        }
        if !self.servers.servers.is_empty() {
            groups = groups.child(body);
            body = self.settings_card();
        }
        macro_rules! flag {
            ($key:ident,$ru:literal,$en:literal) => {
                body = body.child(self.setting(
                    tr(r, $ru, $en),
                    "",
                    self.switch(concat!("notice-", stringify!($key)), c.$key, cx, |v| {
                        v.hub.config.$key = !v.hub.config.$key;
                        v.save_config()
                    }),
                ));
            };
        }
        macro_rules! focus {
            ($key:ident,$ru:literal,$en:literal) => {{
                let choices = [
                    tr(r, "Только уведомлять", "Notify only"),
                    tr(r, "Если не печатаю", "Unless typing"),
                    tr(r, "Всегда переходить", "Always switch"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, name)| (i.to_string(), name.to_string()))
                .collect();
                body = body.child(self.setting(
                    tr(r, $ru, $en),
                    "",
                    self.dropdown(
                        concat!("notice-", stringify!($key)),
                        &c.$key.to_string(),
                        204.,
                        choices,
                        cx,
                        |v, value, _, _| {
                            if let Ok(mode) = value.parse() {
                                v.hub.config.$key = mode;
                                v.save_config()
                            }
                        },
                    ),
                ));
            }};
        }
        focus!(ai_focus, "Запросы подтверждения", "Approval requests");
        flag!(badges, "Значки ИИ на вкладках", "AI badges on tabs");
        flag!(
            sidebar,
            "Индикаторы в списке серверов",
            "Indicators in server list"
        );
        groups = groups.child(self.settings_group(tr(r, "ИИ-агенты", "AI agents"), body));
        body = self.settings_card();
        let terminal = self
            .settings_heading(tr(r, "Терминал пользователя", "User terminal"))
            .justify_between()
            .flex_wrap()
            .when(c.enabled, |row| row.child(rules_button));
        flag!(
            enabled,
            "Распознавать запросы ввода",
            "Detect input prompts"
        );
        if c.enabled {
            focus!(term_focus, "Запросы ввода", "Input prompts");
            flag!(builtin, "Встроенные шаблоны", "Built-in rules");
            flag!(custom, "Пользовательские шаблоны", "Custom rules");
            flag!(dialogs, "Экранные диалоги", "On-screen dialogs");
            flag!(bell, "Сигнал BEL", "Terminal bell");
            let choices = [250, 500, 1000, 1500, 2000, 5000]
                .into_iter()
                .map(|ms| (ms.to_string(), format!("{ms} {}", tr(r, "мс", "ms"))))
                .collect();
            body = body.child(self.setting(
                tr(r, "Пауза в выводе", "Output pause"),
                "",
                self.dropdown(
                    "notice-delay",
                    &c.delay.to_string(),
                    150.,
                    choices,
                    cx,
                    |v, value, _, _| {
                        if let Ok(delay) = value.parse() {
                            v.hub.config.delay = delay;
                            v.save_config()
                        }
                    },
                ),
            ));
        }
        groups = groups.child(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .child(terminal)
                .child(body),
        );
        body = self.settings_card();
        flag!(flash, "Подсветка на панели задач", "Flash taskbar icon");
        flag!(ai_sound, "Звук при запросе ИИ", "AI request sound");
        flag!(
            term_sound,
            "Звук при запросе терминала",
            "Terminal prompt sound"
        );
        flag!(done_sound, "Звук завершения команды", "Completion sound");
        flag!(error_sound, "Звук ошибки команды", "Error sound");
        groups
            .child(self.settings_group(tr(r, "Оповещения Windows", "Windows notifications"), body))
    }
}

impl Client {
    pub(crate) fn tab_activity(&self, id: u64) -> Option<Div> {
        self.compact_activity(self.hub.signal(id))
    }

    pub(crate) fn group_activity(&self, entries: &[&Server]) -> Option<Div> {
        let signal = self.hub.combine(self.tabs.iter().filter_map(|t| {
            let id = &t.server.as_ref()?.id;
            entries
                .iter()
                .any(|s| &s.id == id)
                .then(|| self.hub.signal(t.id))
        }));
        self.compact_activity(signal)
    }

    fn compact_activity(&self, signal: Signal) -> Option<Div> {
        if signal.level == 0 && !signal.input {
            return None;
        }
        let ink = self.event_color(if signal.input || signal.pending > 0 {
            5
        } else {
            signal.level
        });
        let label = match signal.level {
            0 => "!",
            _ if signal.pending > 0 || signal.input => "AI !",
            4 => "AI !",
            2 => "AI ✓",
            _ => "AI",
        };
        Some(
            div()
                .flex_shrink_0()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .bg(Rgba { a: 0.13, ..ink })
                .px(px(5.))
                .rounded(px(5.))
                .child(label),
        )
    }
}
