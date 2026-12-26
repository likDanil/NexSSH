use super::*;
use dialogs::Kind;
mod sidebar;
use gpui::prelude::*;
use gpui_component::Sizable;
use gpui_component::tooltip::Tooltip;
use layout::{icon, row};
pub(crate) use sidebar::Sidebar;
const PALETTE: [&str; 9] = [
    "", "6298ed", "53bdba", "78b971", "e6bc54", "ed9050", "e26870", "b487ed", "91a0b0",
];
fn marker_rgb(digits: &str) -> Option<Rgba> {
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok().map(rgb)
}

impl Client {
    pub fn marker(&self, kind: &str, key: &str) -> Option<Rgba> {
        let c = self.options.value["markers"][kind][key].as_str()?;
        if key.is_empty() {
            return None;
        }
        marker_rgb(c)
    }
    pub fn server_color(&self, s: &Server) -> Option<Rgba> {
        let group = self
            .servers
            .servers
            .iter()
            .find(|p| p.id == s.id)
            .unwrap_or(s)
            .group
            .as_str();
        self.marker("server", &s.id)
            .or_else(|| self.marker("group", group))
    }
    pub fn marker_palette(&self, server: bool, cx: &mut Context<Self>) -> Div {
        let mut line = row().w_full().gap(px(5.)).flex_shrink_0().py_1();
        let label = self.tr("Цвет", "Color");
        let reset = if server {
            self.tr("Как у группы", "Inherit")
        } else {
            self.tr("Без цвета", "None")
        };
        line = line.child(div().flex_1().child(label));
        for (i, color) in PALETTE.into_iter().enumerate() {
            let active = self.links.color == color;
            let v = u32::from_str_radix(color, 16).ok().map(rgb);
            line = line.child(
                row()
                    .id(("marker", i))
                    .justify_center()
                    .rounded(px(7.))
                    .h(px(24.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if active { self.c("text") } else { rgba(0) })
                    .when_some(v, |r, c| {
                        r.w(px(24.)).child(div().size(px(14.)).rounded_full().bg(c))
                    })
                    .when(v.is_none(), |r| r.px_2().text_xs().child(reset))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.links.color = color.into();
                        cx.notify()
                    })),
            );
        }
        let custom = !PALETTE.contains(&self.links.color.as_str())
            && marker_rgb(&self.links.color).is_some();
        line.child(self.marker_color_button(&self.links.color, custom, cx))
    }
    pub fn set_marker(&mut self, kind: &str, key: &str) {
        if key.is_empty() {
            return;
        }
        if marker_rgb(&self.links.color).is_none() {
            if let Some(obj) = self.options.value["markers"][kind].as_object_mut() {
                obj.remove(key);
            }
        } else {
            self.options.value["markers"][kind][key] = self.links.color.clone().into();
        }
    }

    pub fn tr(&self, ru: &'static str, en: &'static str) -> &'static str {
        if self.english { en } else { ru }
    }
    pub fn set_language(&self, w: &mut Window, cx: &mut Context<Self>) {
        nexssh_core::i18n::set_language(if self.english {
            nexssh_core::i18n::Lang::En
        } else {
            nexssh_core::i18n::Lang::Ru
        });
        self.filter.update(cx, |i, cx| {
            i.set_placeholder(self.tr("Поиск серверов", "Search servers"), w, cx)
        });
    }
    pub fn toggle(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        self.btn("sidebar", "sidebar", "", cx, |v, _, _| {
            v.sidebar = !v.sidebar;
            v.save()
        })
    }
    fn server_list(&self, side: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut list = div()
            .id(if side { "side-list" } else { "home-list" })
            .overflow_y_scroll()
            .when(side, |el| el.track_scroll(&self.nav.scroll))
            .min_h_0()
            .flex_1();
        let all = self.matching(cx);
        let query = self.filter.read(cx).value().to_lowercase();
        let filtered = !query.is_empty();
        let buckets: Vec<_> = self.buckets.iter().filter(|b| b.matches(&query)).collect();
        let active_id = self
            .current()
            .and_then(|t| t.server.as_ref())
            .map(|s| &s.id);
        let selected_id = self.picked.as_ref().or(active_id);
        let reveal = side && self.nav.take_reveal() && self.options.boolean("scrollToActiveServer");
        // Indices refer to the rendered children, including group headings and S3 profiles.
        let mut index = 0usize;
        let hover = self.c("hover");
        let muted = self.c("text-2");
        let has_groups = !self.servers.groups.is_empty();
        for group in self
            .servers
            .groups
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(""))
        {
            let entries: Vec<_> = all.iter().copied().filter(|s| s.group == group).collect();
            let profiles: Vec<_> = buckets
                .iter()
                .copied()
                .filter(|p| {
                    p.group == group || group.is_empty() && !self.servers.groups.contains(&p.group)
                })
                .collect();
            if profiles.is_empty() && entries.is_empty() && (filtered || group.is_empty()) {
                continue;
            }
            if has_groups {
                let key = (side, group.to_owned());
                let collapsed = !filtered && self.collapsed.contains(&key);
                let edit = group.to_string();
                let name = if group.is_empty() {
                    self.tr("Без группы", "Ungrouped")
                } else {
                    group
                };
                let stats = side && collapsed && self.options.boolean("groupActivity");
                let current_group =
                    side && collapsed && entries.iter().any(|s| active_id == Some(&s.id));
                if reveal && current_group {
                    self.nav.scroll.scroll_to_item(index);
                }
                index += 1;
                let total = entries.len() + profiles.len();
                let connected = if stats {
                    let ssh = entries
                        .iter()
                        .filter(|s| {
                            self.tabs.iter().any(|t| {
                                t.status == SessionStatus::Connected
                                    && t.server.as_ref().is_some_and(|p| p.id == s.id)
                            })
                        })
                        .count();
                    let s3 = profiles
                        .iter()
                        .filter(|b| {
                            self.tabs.iter().any(|t| {
                                t.status == SessionStatus::Connected
                                    && t.bucket.as_ref().is_some_and(|p| p.profile.id == b.id)
                            })
                        })
                        .count();
                    ssh + s3
                } else {
                    0
                };
                list = list.child(
                    self.draggable(
                        row().id(SharedString::from(format!("group-{side}-{group}"))),
                        reorder::Item::Group(group.into()),
                        name,
                        cx,
                    )
                    .w_full()
                    .h(px(32.))
                    .px(px(4.))
                    .gap(px(8.))
                    .rounded(px(7.))
                    .text_size(px(12.))
                    .text_color(muted)
                    .cursor_pointer()
                    .hover(move |r| r.bg(hover))
                    .when(current_group, |r| {
                        r.child(
                            div()
                                .w(px(3.))
                                .h(px(17.))
                                .rounded_full()
                                .bg(self.c("primary")),
                        )
                    })
                    .when_some(self.marker("group", group), |r, c| {
                        r.child(div().w(px(3.)).h(px(17.)).rounded_full().bg(c))
                    })
                    .child(
                        icon(if collapsed {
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
                    .when(stats, |r| {
                        r.when_some(self.group_activity(&entries), |r, b| r.child(b))
                            .when(connected > 0, |r| {
                                r.child(div().size(px(7.)).rounded_full().bg(self.c("green")))
                            })
                    })
                    .child(div().mr(px(4.)).child(if stats {
                        format!("{connected}/{total}")
                    } else {
                        total.to_string()
                    }))
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        if !v.collapsed.remove(&key) {
                            v.collapsed.insert(key.clone());
                        }
                        cx.notify()
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, _, w, cx| v.dialog(Kind::Group(edit.clone()), w, cx)),
                    ),
                );
                if collapsed {
                    continue;
                }
            }
            for p in profiles {
                index += 1;
                let key = p.tag();
                let active = self.picked.as_ref().map_or_else(
                    || {
                        self.current()
                            .and_then(|t| t.bucket.as_ref())
                            .is_some_and(|b| b.profile.id == p.id)
                    },
                    |picked| picked == &key,
                );
                let live = self.tabs.iter().any(|t| {
                    t.bucket.as_ref().is_some_and(|b| b.profile.id == p.id)
                        && t.status == SessionStatus::Connected
                });
                let open = p.clone();
                let edit = p.clone();
                let context = p.clone();
                let uri = p.label();
                let mut item = row()
                    .id(SharedString::from(format!("bucket-{side}-{key}")))
                    .relative()
                    .w_full()
                    .h(px(if side { 40. } else { 38. }))
                    .cursor_pointer()
                    .rounded(px(7.))
                    .hover(move |r| r.bg(hover))
                    .when(active, |r| {
                        r.bg(self.c("active")).child(
                            div()
                                .absolute()
                                .left(px(1.))
                                .top(px(10.))
                                .w(px(3.))
                                .h(px(20.))
                                .rounded_full()
                                .bg(self.c("primary")),
                        )
                    })
                    .child(
                        icon("globe")
                            .ml(px(8.))
                            .mr(px(7.))
                            .size(px(14.))
                            .text_color(if live { self.c("green") } else { muted }),
                    );
                let name = div().truncate().child(p.name.clone());
                let address = div()
                    .text_color(muted)
                    .text_size(px(12.))
                    .truncate()
                    .child(uri);
                item = if side {
                    item.child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .line_height(px(16.))
                            .child(name)
                            .child(address),
                    )
                } else {
                    item.child(name.w(relative(0.33)))
                        .child(address.flex_1().font_family("JetBrains Mono"))
                        .child(
                            div()
                                .text_color(muted)
                                .text_size(px(11.))
                                .pr(px(4.))
                                .child("S3"),
                        )
                };
                list = list.child(
                    item.child(
                        self.btn(
                            format!("bucket-edit-{side}-{key}"),
                            "more",
                            "",
                            cx,
                            move |v, w, cx| v.s3_form(edit.clone(), w, cx),
                        )
                        .w(px(30.)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, _, w, cx| v.s3_form(context.clone(), w, cx)),
                    )
                    .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                        v.picked = Some(key.clone());
                        w.focus(&v.focus);
                        if !v.double || e.click_count() >= 2 || e.modifiers().control {
                            v.open_bucket(open.clone(), e.modifiers().control, w, cx)
                        }
                        cx.notify()
                    })),
                );
            }
            for s in entries {
                let id = s.id.clone();
                let edit = id.clone();
                let context = id.clone();
                let active = active_id == Some(&id);
                if reveal && active {
                    self.nav.scroll.scroll_to_item(index);
                }
                index += 1;
                let matches = self
                    .tabs
                    .iter()
                    .filter(|t| t.server.as_ref().is_some_and(|r| r.id == id));
                let count = matches.clone().count();
                let state = matches.max_by_key(|t| match t.status {
                    SessionStatus::Connected => 4,
                    SessionStatus::Connecting => 3,
                    _ if t.link.next.is_some() => 2,
                    _ if t.link.lost => 1,
                    _ => 0,
                });
                let dot = state.map_or_else(|| self.c("text-3"), |t| self.dot_color(t, true));
                let label = div()
                    .font_weight(FontWeight::NORMAL)
                    .truncate()
                    .child(s.name.clone());
                let auth = match s.auth {
                    AuthKind::Password => self.tr("Пароль", "Password"),
                    AuthKind::Key => self.tr("Ключ", "Key"),
                    AuthKind::Auto => self.tr("Авто", "Auto"),
                    AuthKind::Agent => self.tr("Агент", "Agent"),
                };
                let mut item = self
                    .draggable(
                        row().id(SharedString::from(format!("server-{side}-{id}"))),
                        reorder::Item::Server(id.clone(), group.into()),
                        &s.name,
                        cx,
                    )
                    .relative()
                    .w_full()
                    .h(px(if side { 40. } else { 38. }))
                    .cursor_pointer()
                    .rounded(px(7.))
                    .hover(move |r| r.bg(hover))
                    .when_some(self.marker("server", &s.id), |r, c| {
                        r.child(
                            div()
                                .absolute()
                                .left(px(5.))
                                .top(px(10.))
                                .w(px(3.))
                                .h(px(20.))
                                .rounded_full()
                                .bg(c),
                        )
                    })
                    .when(selected_id == Some(&id), |r| r.bg(self.c("active")))
                    .when(active, |r| {
                        r.child(
                            div()
                                .absolute()
                                .left(px(1.))
                                .top(px(10.))
                                .w(px(3.))
                                .h(px(20.))
                                .rounded_full()
                                .bg(self.c("primary")),
                        )
                    });
                let highlight = Hsla::from(self.c("primary")).opacity(0.13);
                let indicator = side && self.options.text("openTabClick") == "indicator";
                let dot = div().size(px(7.)).rounded_full().bg(dot);
                item = if indicator {
                    let key = id.clone();
                    let hint = self.tr("Перейти к открытой вкладке", "Switch to open tab");
                    item.child(
                        row()
                            .absolute()
                            .left_0()
                            .top_0()
                            .w(px(29.))
                            .h_full()
                            .justify_center()
                            .id(SharedString::from(format!("indicator-{id}")))
                            .rounded(px(6.))
                            .when(count > 0, |b| {
                                b.cursor_pointer()
                                    .hover(move |s| s.bg(highlight))
                                    .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
                            })
                            .when(count == 0, |b| b.cursor(CursorStyle::Arrow))
                            .child(dot)
                            .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                                cx.stop_propagation();
                                v.server_click(&key, true, e, w, cx)
                            })),
                    )
                } else {
                    item.child(dot.absolute().left(px(12.)))
                };
                if side {
                    item = item.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .ml(px(29.))
                            .flex()
                            .flex_col()
                            .line_height(px(17.))
                            .child(label)
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(15.))
                                    .text_color(muted)
                                    .truncate()
                                    .child(s.host.clone()),
                            ),
                    );
                } else {
                    item = item
                        .child(div().w(relative(0.36)).pl(px(29.)).pr(px(7.)).child(label))
                        .child(
                            div()
                                .w(relative(0.42))
                                .truncate()
                                .text_size(px(12.))
                                .text_color(muted)
                                .font_family("JetBrains Mono")
                                .child(s.destination()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_right()
                                .pr(px(4.))
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(auth),
                        );
                }
                list = list.child(
                    item.when(
                        side && count > 1 && self.options.boolean("showTabCount"),
                        |r| r.child(self.tab_counter(&id, count, cx)),
                    )
                    .when_some(self.server_badge(&s.id, cx), |r, b| r.child(b))
                    .child(
                        self.btn(
                            format!("edit-{side}-{edit}"),
                            "more",
                            "",
                            cx,
                            move |v, w, cx| {
                                if let Some(s) = v.core.store.get(&edit) {
                                    v.dialog(Kind::Edit(Box::new(s)), w, cx)
                                }
                            },
                        )
                        .w(px(30.)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, _, w, cx| {
                            if let Some(s) = v.core.store.get(&context) {
                                v.dialog(Kind::Edit(Box::new(s)), w, cx)
                            }
                        }),
                    )
                    .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                        if side {
                            return v.server_click(&id, false, e, w, cx);
                        }
                        v.picked = Some(id.clone());
                        w.focus(&v.focus);
                        if !v.double || e.click_count() >= 2 || e.modifiers().control {
                            if !e.modifiers().control
                                && let Some(tab) = v
                                    .tabs
                                    .iter()
                                    .find(|t| t.server.as_ref().is_some_and(|r| r.id == id))
                            {
                                v.select(Some(tab.id), w, cx)
                            } else if let Some(s) = v.core.store.get(&id) {
                                v.connect(Some(s), None, w, cx)
                            }
                        }
                        cx.notify()
                    })),
                )
            }
        }
        if buckets.is_empty() && all.is_empty() && (!has_groups || filtered) {
            list = list.child(
                div()
                    .pl(px(6.))
                    .pt(px(10.))
                    .text_color(muted)
                    .child(if filtered {
                        self.tr("Ничего не найдено", "No matches")
                    } else {
                        self.tr("Серверов пока нет.", "No servers yet.")
                    }),
            )
        }
        list
    }
    fn pick_ssh_config(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.add_hover = false;
        let mut picker = rfd::AsyncFileDialog::new()
            .set_title(self.tr("Выберите файл конфигурации SSH", "Select SSH config file"));
        if let Some(dir) = nexssh_core::ssh_dir().filter(|d| d.is_dir()) {
            picker = picker.set_directory(dir)
        }
        let core = self.core.clone();
        let runtime = self.runtime.handle().clone();
        cx.spawn_in(w, async move |view, cx| {
            let Some(file) = picker.pick_file().await else {
                return;
            };
            let result = runtime
                .spawn_blocking(move || core.import_ssh_config(Some(file.path()), ""))
                .await;
            let _ = view.update_in(cx, |v, _, cx| {
                v.servers = v.core.store.snapshot();
                v.notice = match result {
                    Ok(Ok(report)) => format!(
                        "{} {}",
                        v.tr("Найдено серверов —", "Servers found —"),
                        report.found
                    ),
                    Ok(Err(e)) => e.to_string(),
                    Err(e) => e.to_string(),
                };
                cx.notify()
            });
        })
        .detach()
    }
    pub fn side(&self, cx: &mut Context<Self>) -> Div {
        let muted = self.c("text-2");
        let compact = self.compact;
        let show_search =
            !compact || self.compact_search || !self.filter.read(cx).value().is_empty();
        let search = row()
            .h(px(30.))
            .rounded(px(7.))
            .bg(self.c(if self.theme == 0 { "input" } else { "hover" }))
            .px(px(10.))
            .gap(px(0.))
            .child(icon("search").size(px(14.)).text_color(muted))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.filter)
                        .appearance(false)
                        .bordered(false)
                        .small(),
                ),
            );
        let nav = |label| if compact { "" } else { label };
        let servers = self
            .btn(
                "home",
                "server",
                nav(self.tr("Серверы", "Servers")),
                cx,
                |v, w, cx| v.select(None, w, cx),
            )
            .when(!compact && self.active.is_none(), |r| {
                r.bg(self.c("active"))
            });
        let quick = self.btn(
            "quick",
            "zap",
            nav(self.tr("Подключиться", "Quick Connect")),
            cx,
            |v, w, cx| v.dialog(Kind::Quick, w, cx),
        );
        let shell = row()
            .id("shell")
            .h(px(30.))
            .rounded(px(7.))
            .cursor_pointer()
            .when(compact, |r| r.w(px(36.)))
            .hover({
                let hover = self.c("hover");
                move |r| r.bg(hover)
            })
            .child(
                icon("terminal")
                    .size(px(16.))
                    .ml(px(if compact { 4. } else { 10. }))
                    .text_color(self.c("text-2")),
            )
            .child(div().flex_1().min_w_0().truncate().when(!compact, |r| {
                r.ml(px(9.))
                    .child(self.tr("Локальный терминал", "Local terminal"))
            }))
            .child(
                self.btn("shells", "chevronDown", "", cx, |v, w, cx| {
                    v.shell_click += 1;
                    v.dialog(Kind::Shell, w, cx)
                })
                .w(px(if compact { 12. } else { 25. }))
                .h(px(28.)),
            )
            .on_click(cx.listener(|v, e: &ClickEvent, w, cx| {
                v.shell_click += 1;
                if !v.double || e.click_count() >= 2 {
                    v.connect(None, None, w, cx);
                    return;
                }
                let token = v.shell_click;
                cx.spawn_in(w, async move |view, cx| {
                    Timer::after(Duration::from_millis(500)).await;
                    let _ = view.update_in(cx, |v, w, cx| {
                        if token == v.shell_click && v.modal.is_none() && v.sidebar {
                            v.dialog(Kind::Shell, w, cx)
                        }
                    });
                })
                .detach();
            }));
        let settings = self.btn(
            "settings",
            "settings",
            nav(self.tr("Настройки", "Settings")),
            cx,
            |v, w, cx| v.dialog(Kind::Settings, w, cx),
        );
        let toggle = self
            .btn(
                "compact",
                if compact { "chevronDown" } else { "chevronUp" },
                "",
                cx,
                |v, _, _| {
                    v.compact = !v.compact;
                    v.compact_search = false;
                    v.save()
                },
            )
            .w(px(26.));
        let mut body = div()
            .flex()
            .flex_col()
            .px(px(10.))
            .pt(px(4.))
            .flex_shrink_0()
            .h(px(if compact {
                if show_search { 80. } else { 42. }
            } else {
                177.
            }));
        if compact {
            body = body.child(
                row()
                    .justify_between()
                    .child(self.btn("filter", "search", "", cx, |v, w, cx| {
                        v.compact_search = !v.compact_search;
                        v.filter.update(cx, |s, cx| {
                            if v.compact_search {
                                s.focus(w, cx)
                            } else {
                                s.set_value("", w, cx)
                            }
                        });
                    }))
                    .child(servers)
                    .child(quick)
                    .child(shell)
                    .child(settings)
                    .child(toggle),
            );
            if show_search {
                body = body.child(search.mt(px(6.)))
            }
        } else {
            body = body
                .child(
                    row()
                        .gap(px(4.))
                        .child(search.flex_1().min_w_0().mr(px(2.)))
                        .child(toggle),
                )
                .child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(servers)
                        .child(quick)
                        .child(shell)
                        .child(settings),
                );
        }
        let divider = || {
            div()
                .w_full()
                .h(px(1.))
                .flex_shrink_0()
                .bg(self.c("border-soft"))
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .h_full()
            .w(px(self.sidebar_width))
            .child(
                row()
                    .h(px(40.))
                    .flex_shrink_0()
                    .pl(px(16.))
                    .pr(px(10.))
                    .gap(px(9.))
                    .child(
                        div()
                            .h_full()
                            .flex()
                            .items_center()
                            .window_control_area(WindowControlArea::Drag)
                            .child(logo(20.)),
                    )
                    .when(self.sidebar_width > 262., |r| {
                        r.child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("NexSSH"),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(muted)
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("version")
                                    .cursor_pointer()
                                    .child(env!("CARGO_PKG_VERSION"))
                                    .on_click(cx.listener(|v, e: &ClickEvent, w, cx| {
                                        if e.click_count() == 2 {
                                            v.dialog(Kind::Settings, w, cx);
                                            if let Some(m) = v.modal.as_mut() {
                                                m.page = dialogs::panels::ABOUT;
                                            }
                                            cx.notify()
                                        }
                                    })),
                            )
                            .when(self.updater.offer(), |r| {
                                r.child(div().size(px(5.)).rounded_full().bg(self.c("amber")))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .h_full()
                                    .window_control_area(WindowControlArea::Drag),
                            ),
                    )
                    .child(self.bell(cx))
                    .child(self.toggle(cx)),
            )
            .child(body)
            .child(divider())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .pt(px(3.))
                    .px(px(10.))
                    .flex()
                    .flex_col()
                    .child(self.server_list(true, cx)),
            )
            .child(divider())
            .child(
                row()
                    .h(px(49.))
                    .px(px(10.))
                    .gap(px(4.))
                    .flex_shrink_0()
                    .child(
                        self.btn(
                            "add",
                            "plus",
                            self.tr("Добавить сервер", "Add Server"),
                            cx,
                            |v, w, cx| v.dialog(Kind::Edit(Box::default()), w, cx),
                        )
                        .text_color(muted)
                        .flex_1()
                        .on_mouse_move(cx.listener(|v, _, _, cx| {
                            if !v.add_hover {
                                v.add_hover = true;
                                cx.notify()
                            }
                        })),
                    )
                    .child(self.btn("import-ssh", "import", "", cx, |v, w, cx| {
                        v.pick_ssh_config(w, cx)
                    })),
            )
            .when(self.add_hover && self.modal.is_none(), |r| {
                r.child(
                    div()
                        .absolute()
                        .bottom(px(42.))
                        .left(px(10.))
                        .right(px(42.))
                        .occlude()
                        .pb(px(3.))
                        .child(
                            div()
                                .bg(self.c("bg"))
                                .rounded(px(9.))
                                .border_1()
                                .border_color(self.c("border"))
                                .shadow_lg()
                                .p(px(4.))
                                .child(
                                    self.btn(
                                        "s3",
                                        "globe",
                                        self.tr("Добавить S3-бакет", "Add S3 bucket"),
                                        cx,
                                        |v, w, cx| {
                                            v.add_hover = false;
                                            v.show_s3(w, cx)
                                        },
                                    )
                                    .w_full()
                                    .px(px(6.))
                                    .gap(px(5.)),
                                ),
                        ),
                )
            })
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top(px(40.))
                    .bottom_0()
                    .w(px(4.))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, e: &MouseDownEvent, _, cx| {
                            if e.click_count == 2 {
                                v.sidebar_width = 240.;
                                v.save();
                                cx.notify()
                            } else {
                                v.resize_from = Some((e.position.x.into(), v.sidebar_width))
                            }
                        }),
                    ),
            )
    }
    pub fn home(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let add = self.tr("Добавить сервер", "Add Server");
        let primary = self.c("primary");
        if !self.servers.servers.is_empty() || !self.buckets.is_empty() {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .px(px(27.))
                .pt(px(25.))
                .pb(px(11.))
                .child(
                    row()
                        .items_start()
                        .h(px(58.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(20.))
                                        .line_height(px(28.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(self.tr("Серверы", "Servers")),
                                )
                                .child(div().text_color(self.c("text-2")).child(format!(
                                    "{} {}",
                                    self.tr("Сохранено серверов", "Saved servers"),
                                    self.servers.servers.len() + self.buckets.len()
                                ))),
                        )
                        .child(
                            self.btn(
                                "home-s3",
                                "globe",
                                if narrow {
                                    "S3"
                                } else {
                                    self.tr("Добавить S3-бакет", "Add S3 bucket")
                                },
                                cx,
                                |v, w, cx| v.show_s3(w, cx),
                            )
                            .mr(px(6.))
                            .bg(self.c("elevated"))
                            .border_1()
                            .border_color(self.c("control-border")),
                        )
                        .child(
                            self.btn("home-add", "plus", add, cx, |v, w, cx| {
                                v.dialog(Kind::Edit(Box::default()), w, cx)
                            })
                            .w(px(149.))
                            .bg(self.c("elevated"))
                            .border_1()
                            .border_color(self.c("control-border")),
                        ),
                )
                .child(self.server_list(false, cx));
        }
        let first = row()
            .child(self.btn("welcome-s3", "globe", "S3", cx, |v, w, cx| v.show_s3(w, cx)))
            .gap(px(8.))
            .child(
                self.btn("welcome-add", "plus", add, cx, |v, w, cx| {
                    v.dialog(Kind::Edit(Box::default()), w, cx)
                })
                .px(px(13.))
                .bg(primary)
                .text_color(self.c("primary-text")),
            )
            .child(
                self.btn(
                    "welcome-import",
                    "import",
                    self.tr("Импорт SSH-конфига", "Import SSH config"),
                    cx,
                    |v, w, cx| v.pick_ssh_config(w, cx),
                )
                .px(px(13.))
                .bg(self.c("elevated"))
                .border_1()
                .border_color(self.c("control-border")),
            );
        let second = row()
            .gap(px(8.))
            .child(self.btn(
                "connect-now",
                "zap",
                self.tr("Быстрое подключение", "Quick connect"),
                cx,
                |v, w, cx| v.dialog(Kind::Quick, w, cx),
            ))
            .child(self.btn(
                "start-local",
                "terminal",
                self.tr("Локальный терминал", "Local terminal"),
                cx,
                |v, w, cx| v.connect(None, None, w, cx),
            ));
        div()
            .size_full()
            .px(px(20.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(logo(64.))
            .child(
                div()
                    .mt(px(18.))
                    .text_size(px(20.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.tr("Добро пожаловать в NexSSH", "Welcome to NexSSH")),
            )
            .child(
                div()
                    .mt(px(8.))
                    .line_height(px(17.))
                    .text_center()
                    .text_color(self.c("text-2"))
                    .child(self.tr(
                        "Добавьте первый сервер или импортируйте хосты из файла конфигурации SSH.",
                        "Add your first server or import hosts from an SSH config file.",
                    )),
            )
            .child(
                row()
                    .mt(px(22.))
                    .gap(px(8.))
                    .when(narrow, |r| r.flex_col())
                    .child(first)
                    .child(second),
            )
            .child(
                div()
                    .mt(px(18.))
                    .text_center()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(self.c("text-3"))
                    .child(self.tr(
                        "Нажмите Ctrl+K в любой момент, чтобы искать серверы и выполнять команды.",
                        "Press Ctrl+K at any time to search servers and run commands.",
                    )),
            )
    }
}
fn logo(n: f32) -> Img {
    img("nex/logo.png").object_fit(ObjectFit::Fill).size(px(n))
}

#[cfg(test)]
mod tests {
    use super::{PALETTE, marker_rgb, rgb};
    #[test]
    fn marker_accepts_any_six_hex_digits_and_keeps_presets() {
        for value in PALETTE.iter().skip(1) {
            assert!(marker_rgb(value).is_some());
        }
        assert_eq!(marker_rgb("5a09Ce"), Some(rgb(0x5a09ce)));
        assert_eq!(marker_rgb("000000"), Some(rgb(0)));
        for value in [
            "",
            "abc",
            "#acc334",
            "bad1234",
            "1xyz56",
            "+aaaab",
            "ааббвв",
        ] {
            assert!(marker_rgb(value).is_none());
        }
    }
}
