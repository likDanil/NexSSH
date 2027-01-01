use super::*;
use dialogs::Kind;
use gpui::prelude::*;
use native_extensions::{Slot, compose};

pub const THEMES: [&str; 4] = ["light", "graphite", "black", "navy"];
pub fn row() -> Div {
    div().flex().flex_row().items_center()
}

pub fn icon(name: &str) -> Svg {
    svg()
        .text_color(rgb(0x858c96))
        .path(format!("nex/{name}.svg"))
        .size(px(16.))
        .flex_shrink_0()
}

struct TabDrag {
    owner: EntityId,
    session: SessionId,
}

pub(super) struct TabDragPreview {
    scroll: ScrollHandle,
    color: Rgba,
}

fn tab_insertion(scroll: &ScrollHandle, position: Point<Pixels>) -> Option<(usize, Pixels)> {
    if !scroll.bounds().contains(&position) {
        return None;
    }
    let offset = scroll.offset().x;
    let count = scroll.children_count();
    for index in 0..count {
        let bounds = scroll.bounds_for_item(index)?;
        if position.x < bounds.center().x + offset {
            return Some((index, bounds.left() + offset));
        }
    }
    let last = scroll.bounds_for_item(count.checked_sub(1)?)?;
    Some((count, last.right() + offset))
}

fn tab_edge_scroll(scroll: &ScrollHandle, position: Point<Pixels>) -> Pixels {
    let bounds = scroll.bounds();
    let offset = scroll.offset().x;
    if !bounds.contains(&position) {
        return offset;
    }
    let edge = px(18.).min(bounds.size.width / 2.);
    if position.x < bounds.left() + edge {
        (offset + px(6.)).min(px(0.))
    } else if position.x > bounds.right() - edge {
        (offset - px(6.)).max(-scroll.max_offset().width)
    } else {
        offset
    }
}

impl Render for TabDragPreview {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if tab_edge_scroll(&self.scroll, w.mouse_position()) != self.scroll.offset().x {
            let preview = cx.entity().downgrade();
            let scroll = self.scroll.clone();
            w.on_next_frame(move |w, cx| {
                if cx.has_active_drag() && preview.upgrade().is_some() {
                    let x = tab_edge_scroll(&scroll, w.mouse_position());
                    scroll.set_offset(point(x, scroll.offset().y));
                    w.refresh();
                }
            });
        }
        let scroll = self.scroll.clone();
        let color = self.color;
        canvas(
            |_, _, _| {},
            move |_, _, w, _| {
                if let Some((_, x)) = tab_insertion(&scroll, w.mouse_position()) {
                    let viewport = scroll.bounds();
                    let x = x.min(viewport.right() - px(2.)).max(viewport.left());
                    let marker = Bounds::new(
                        point(x, viewport.top() + px(1.)),
                        size(px(2.), viewport.size.height - px(2.)),
                    );
                    w.paint_quad(fill(marker, color));
                }
            },
        )
    }
}

impl Client {
    fn drop_tab(&mut self, drag: &TabDrag, w: &mut Window, cx: &mut Context<Self>) {
        if drag.owner != cx.entity_id() {
            return;
        }
        let Some((slot, _)) = tab_insertion(&self.tabs_scroll, w.mouse_position()) else {
            return;
        };
        let Some(from) = self.tabs.iter().position(|tab| tab.id == drag.session) else {
            return;
        };
        if slot > self.tabs.len() || slot == from || slot == from + 1 {
            return;
        }
        let tab = self.tabs.remove(from);
        let at = if slot > from { slot - 1 } else { slot };
        let boundary = self.tabs.partition_point(|t| t.pinned);
        self.tabs.insert(
            if tab.pinned {
                at.min(boundary)
            } else {
                at.max(boundary)
            },
            tab,
        );
        self.sync_tab_view();
        cx.notify();
    }

    pub fn c(&self, key: &str) -> Rgba {
        if let Some(color) = self.extensions.color(key) {
            return rgb(color);
        }
        static COLORS: std::sync::LazyLock<Vec<std::collections::HashMap<&str, u32>>> =
            std::sync::LazyLock::new(|| {
                THEMES
                    .iter()
                    .map(|name| {
                        include_str!("../../ui/src/app.css")
                            .split_once(&format!(":root[data-theme='{name}'] {{"))
                            .unwrap()
                            .1
                            .split_once('}')
                            .unwrap()
                            .0
                            .lines()
                            .filter_map(|line| {
                                let (key, value) =
                                    line.trim().strip_prefix("--")?.split_once(": #")?;
                                let v = value.trim_end_matches(';');
                                let hex = if v.len() == 3 {
                                    v.chars().flat_map(|ch| [ch, ch]).collect()
                                } else {
                                    v.to_owned()
                                };
                                Some((key, u32::from_str_radix(&hex, 16).ok()?))
                            })
                            .collect()
                    })
                    .collect()
            });
        rgb(*COLORS[self.theme].get(key).unwrap_or(&0x868a92))
    }
    pub fn btn(
        &self,
        id: impl Into<SharedString>,
        symbol: &str,
        label: &str,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let primary = matches!(
            id.as_str(),
            "submit"
                | "welcome-add"
                | "remote-qr"
                | "remote-confirm"
                | "add-association"
                | "backup-export"
        );
        let hover = if primary {
            self.c("primary")
        } else {
            match symbol {
                "winClose" => rgb(0xc42b1c),
                _ => self.c("hover"),
            }
        };
        row()
            .id(id)
            .h(px(30.))
            .flex_shrink_0()
            .gap(px(9.))
            .px(px(10.))
            .when(label.is_empty(), |r| r.px_0().justify_center().w(px(28.)))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .when(!symbol.is_empty(), |b| {
                b.child(
                    icon(symbol)
                        .size(px(if symbol.starts_with("win") { 16. } else { 15. }))
                        .text_color(self.c(if primary { "primary-text" } else { "text-2" })),
                )
            })
            .when(!label.is_empty(), |b| {
                b.child(div().min_w_0().truncate().child(label.to_owned()))
            })
            .on_click(cx.listener(move |v, _: &ClickEvent, w, cx| {
                cx.stop_propagation();
                act(v, w, cx);
                cx.notify()
            }))
    }
    fn title(&self, cx: &mut Context<Self>) -> Div {
        let arrow = std::rc::Rc::new(std::cell::Cell::new(Point::<Pixels>::default()));
        let anchor = arrow.clone();
        let mut tabs = row()
            .id("tabs")
            .track_scroll(&self.tabs_scroll)
            .overflow_x_scroll()
            .min_w_0()
            .gap(px(2.))
            .on_drop(cx.listener(Self::drop_tab));
        for tab in &self.tabs {
            let id = tab.id;
            let active = self.active == Some(id);
            let color = self.dot_color(tab, true);
            let hover = self.c("hover");
            let owner = cx.entity();
            let scroll = self.tabs_scroll.clone();
            let primary = self.c("primary");
            let label = row()
                .id(("tab-label", id))
                .h_full()
                .min_w_0()
                .flex_grow()
                .cursor_pointer()
                .on_click(cx.listener(move |v, _, w, cx| v.select(Some(id), w, cx)))
                .when(self.tabs.len() > 1, |label| {
                    label.on_drag(
                        TabDrag {
                            owner: owner.entity_id(),
                            session: id,
                        },
                        move |_, _, _, cx| {
                            let preview = cx.new(|_| TabDragPreview {
                                scroll: scroll.clone(),
                                color: primary,
                            });
                            owner.update(cx, |v, _| v.tab_drag = Some(preview.downgrade()));
                            preview
                        },
                    )
                })
                .when(tab.remote, |label| {
                    label.child(
                        div()
                            .ml(px(10.))
                            .mr(px(7.))
                            .size(px(8.))
                            .rounded_full()
                            .bg(color),
                    )
                })
                .when(!tab.remote, |label| {
                    label.child(
                        icon(if tab.bucket.is_some() {
                            "globe"
                        } else {
                            "terminal"
                        })
                        .ml(px(6.))
                        .mr(px(5.))
                        .size(px(14.))
                        .text_color(color),
                    )
                })
                .child(
                    div()
                        .truncate()
                        .min_w_0()
                        .flex_grow()
                        .text_color(self.c(if active { "text" } else { "text-2" }))
                        .font_weight(FontWeight::NORMAL)
                        .child(tab.title.clone()),
                );
            tabs = tabs.child(
                row()
                    .id(SharedString::from(format!("tab{id}")))
                    .relative()
                    .h(px(30.))
                    .min_w(px(96.))
                    .max_w(px(200.))
                    .flex_shrink_0()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(transparent_black())
                    .when(!active, |t| t.hover(move |s| s.bg(hover)))
                    .when(active, |r| {
                        r.bg(self.c("surface"))
                            .border_color(self.c(if self.theme == 0 {
                                "control-border"
                            } else {
                                "border-soft"
                            }))
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(-1.))
                                    .left(relative(0.5))
                                    .ml(px(-21.))
                                    .w(px(42.))
                                    .h(px(2.))
                                    .rounded_full()
                                    .bg(self.c("primary")),
                            )
                    })
                    .when_some(
                        tab.server.as_ref().and_then(|s| self.server_color(s)),
                        |t, color| {
                            t.child(
                                div()
                                    .absolute()
                                    .left(px(2.))
                                    .top(px(6.))
                                    .h(px(16.))
                                    .w(px(3.))
                                    .rounded_full()
                                    .bg(color),
                            )
                        },
                    )
                    .child(label)
                    .when_some(self.tab_badge(id, cx), |r, b| r.child(b))
                    .when(tab.pinned, |r| {
                        r.child(
                            icon("pin")
                                .size(px(14.))
                                .mx(px(7.))
                                .text_color(self.c("text-2")),
                        )
                    })
                    .when(!tab.pinned, |r| {
                        r.child(
                            self.btn(format!("close{id}"), "x", "", cx, move |v, w, cx| {
                                v.close(id, w, cx)
                            })
                            .w(px(18.))
                            .h(px(18.))
                            .ml(px(7.))
                            .mr(px(5.)),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                            cx.stop_propagation();
                            v.dialog(Kind::TabOptions(id), w, cx);
                            v.modal.as_mut().unwrap().anchor = Some(e.position);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |v, _, w, cx| v.close(id, w, cx)),
                    ),
            );
        }
        row()
            .h(px(40.))
            .pl(px(4.))
            .flex_shrink_0()
            .when(!self.sidebar, |r| {
                r.child(self.toggle(cx)).child(self.bell(cx))
            })
            .child(tabs)
            .child(self.btn("new", "plus", "", cx, |v, w, cx| {
                v.dialog(Kind::Quick, w, cx)
            }))
            .child(
                self.btn("new-menu", "chevronDown", "", cx, move |v, w, cx| {
                    v.dialog(Kind::NewTab, w, cx);
                    if let Some(m) = &mut v.modal {
                        m.anchor = Some(anchor.get())
                    }
                })
                .relative()
                .child(
                    canvas(
                        move |bounds, _, _| arrow.set(bounds.origin),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .w(px(20.))
                .h(px(28.)),
            )
            .child(self.window_drag())
            .when(self.current().is_some_and(|t| t.bucket.is_none()), |r| {
                r.child(
                    self.btn("session-menu", "more", "", cx, |v, w, cx| {
                        v.dialog(Kind::Session, w, cx)
                    })
                    .mr(px(10.)),
                )
            })
            .child(self.window_buttons(cx))
    }
    pub(crate) fn window_drag(&self) -> Div {
        Self::caption_area(div().flex_1().min_w(px(18.)).h_full())
    }
    pub(crate) fn caption_area(area: Div) -> Div {
        area.window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |e, w, _| {
                if e.click_count == 2 {
                    Self::toggle_maximize(w)
                } else {
                    w.start_window_move()
                }
            })
    }
    pub(crate) fn toggle_maximize(w: &Window) {
        // GPUI 0.2.2 on Windows only implements the maximize half of zoom_window.
        #[cfg(windows)]
        if w.is_maximized() {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            use windows::Win32::{
                Foundation::HWND,
                UI::WindowsAndMessaging::{SW_RESTORE, ShowWindowAsync},
            };
            if let Ok(handle) = HasWindowHandle::window_handle(w)
                && let RawWindowHandle::Win32(win) = handle.as_raw()
            {
                // SAFETY: this is the live native handle borrowed from the current GPUI window.
                unsafe {
                    let _ = ShowWindowAsync(HWND(win.hwnd.get() as *mut _), SW_RESTORE);
                }
                return;
            }
        }
        w.zoom_window();
    }
    pub(crate) fn window_buttons(&self, cx: &mut Context<Self>) -> Div {
        let zoom = if self.maximized {
            "winRestore"
        } else {
            "winMax"
        };
        let mut buttons = row().flex_shrink_0();
        for button in [
            self.btn("window-min", "winMin", "", cx, |_, w, _| {
                w.minimize_window()
            }),
            self.btn("window-max", zoom, "", cx, |_, w, _| {
                Self::toggle_maximize(w)
            }),
            self.btn("window-quit", "winClose", "", cx, |v, w, cx| {
                if v.request_close(w, cx) {
                    w.remove_window()
                }
            }),
        ] {
            buttons = buttons.child(button.w(px(46.)).h(px(40.)).rounded_none().justify_center());
        }
        buttons
    }
    pub(crate) fn command_text(&self) -> Option<String> {
        self.command_text_for(false)
    }
    pub(crate) fn command_text_for(&self, search: bool) -> Option<String> {
        if !self.options.boolean("agentsEnabled") || !self.options.boolean("showAgentCommands") {
            return None;
        }
        let text = self.integration.commands_with_waiting(
            self.current()?.id,
            self.options.text("language"),
            search,
            |id| self.hub.waiting(id),
        );
        (!text.is_empty()).then_some(text)
    }
    fn commands_space(&self) -> f32 {
        (self.viewport_height - 46. - if self.show_status { 32. } else { 0. }).max(160.)
    }
    pub(crate) fn commands_height(&self) -> f32 {
        if self.commands_collapsed {
            36.
        } else {
            let avail = self.commands_space();
            (avail * self.commands_fraction).clamp(128., (avail - 120.).max(128.))
        }
    }
    fn command_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.integration.hidden {
            return None;
        }
        let text = if let Some(snapshot) = self.current().and_then(|t| t.panel.finding.as_ref()) {
            snapshot.clone()
        } else {
            self.command_text()?.into()
        };
        let hover = self.c("text-2");
        Some(
            div()
                .mx(px(6.))
                .h(px(self.commands_height()))
                .bg(self.c("surface"))
                .rounded(px(7.))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(7.))
                        .w_full()
                        .flex_shrink_0()
                        .cursor_row_resize()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w(px(42.))
                                .h(px(3.))
                                .rounded_full()
                                .bg(self.c("control-border")),
                        )
                        .hover(move |s| s.bg(hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|v, e: &MouseDownEvent, _, cx| {
                                if e.click_count == 2 {
                                    v.commands_collapsed = false;
                                    v.commands_fraction = 1. / 3.;
                                    cx.notify();
                                } else {
                                    v.resize_commands =
                                        Some((e.position.y.into(), v.commands_height()));
                                }
                            }),
                        ),
                )
                .child(self.command_header(cx).h(px(29.)).flex_shrink_0())
                .when(!self.commands_collapsed, |r| {
                    r.child(self.transcript(text, cx))
                }),
        )
    }
    fn metric_target(&self, item: Div, index: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        item.id(("status-meter", index))
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .on_hover(cx.listener(move |v, hover: &bool, _, cx| {
                if *hover {
                    v.metric_hover = Some(index)
                } else if v.metric_hover == Some(index) {
                    v.metric_hover = None
                }
                cx.notify()
            }))
    }
    fn status(&self, expanded: bool, cx: &mut Context<Self>) -> Div {
        let Some(t) = self.current() else {
            return div();
        };
        let color = self.dot_color(t, false);
        let id = t.id;
        let info =
            if t.remote && (t.status != SessionStatus::Connected || t.link.recovered.is_some()) {
                t.link.text(self.english)
            } else {
                String::new()
            };
        let host = t
            .server
            .as_ref()
            .map(|s| s.destination())
            .unwrap_or_else(|| t.title.clone());
        let mut bar = row()
            .h(px(26.))
            .pl(px(12.))
            .pr(px(14.))
            .flex_shrink_0()
            .gap(px(16.))
            .text_size(px(11.5))
            .text_color(self.c("text-2"))
            .child(
                row()
                    .id("status")
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .cursor_pointer()
                    .child(div().size(px(6.)).rounded_full().bg(color))
                    .child(div().truncate().child(host))
                    .when(!info.is_empty(), |r| {
                        r.child(div().text_color(color).truncate().child(info.clone()))
                    })
                    .when(info.is_empty() && !self.notice.is_empty(), |r| {
                        r.child(self.extension_notice(cx))
                    })
                    .on_click(cx.listener(|v, _, w, cx| v.dialog(Kind::Log, w, cx))),
            );
        if t.link.next.is_some() || t.link.auto {
            if t.link.next.is_some() {
                bar = bar.child(self.btn(
                    "now",
                    "refresh",
                    self.tr("Сейчас", "Retry now"),
                    cx,
                    move |v, w, cx| v.retry_now(id, w, cx),
                ));
            }
            return bar.child(self.btn(
                "stop-retry",
                "x",
                self.tr("Отмена", "Cancel"),
                cx,
                move |v, _, cx| {
                    v.cancel_retry(id);
                    cx.notify()
                },
            ));
        }
        if t.status != SessionStatus::Connected {
            return bar;
        }
        if let Some(badge) = self.keyboard_badge(keyboard::Place::Status) {
            bar = bar.child(badge);
        }
        let Some(data) = self.metrics.get(t.id, self.english) else {
            return bar;
        };
        let mut tip = None;
        if (expanded || data.rows.is_empty()) && !data.uptime.is_empty() {
            bar = bar.child(
                self.metric_target(
                    div()
                        .text_color(self.c("text-3"))
                        .child(data.uptime.clone()),
                    0,
                    cx,
                ),
            );
            if self.metric_hover == Some(0) {
                tip = Some(&data.uptime_tip)
            }
        }
        for (index, m) in data.rows.iter().enumerate() {
            let color = self.c(match m.level {
                2 => "red",
                1 => "amber",
                _ => "text-2",
            });
            let mut meter = row()
                .gap(px(6.))
                .child(div().text_color(self.c("text-3")).child(m.label.clone()));
            if expanded {
                let runs = m.graph.clone();
                meter = meter.child(
                    div()
                        .w(px(60.))
                        .h(px(16.))
                        .bg(Hsla::from(self.c("active")).opacity(0.7))
                        .rounded(px(3.))
                        .overflow_hidden()
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, _, w, _| {
                                    let pos = |x: f64, y: f64| {
                                        bounds.origin + point(px(x as f32), px(y as f32))
                                    };
                                    for run in runs {
                                        let mut area = PathBuilder::fill();
                                        let mut line = PathBuilder::stroke(px(1.25));
                                        area.move_to(pos(run[0].0, 16.));
                                        for (i, (x, y)) in run.iter().copied().enumerate() {
                                            area.line_to(pos(x, y));
                                            if i == 0 {
                                                line.move_to(pos(x, y))
                                            } else {
                                                line.line_to(pos(x, y))
                                            }
                                        }
                                        area.line_to(pos(run[run.len() - 1].0, 16.));
                                        area.close();
                                        if let Ok(path) = area.build() {
                                            w.paint_path(path, Hsla::from(color).opacity(0.18))
                                        }
                                        if let Ok(path) = line.build() {
                                            w.paint_path(path, color)
                                        }
                                    }
                                },
                            )
                            .size_full(),
                        ),
                );
            }
            meter = meter.child(
                div()
                    .min_w(px(32.))
                    .when(m.level == 2, |d| d.text_color(color))
                    .child(m.value.clone()),
            );
            bar = bar.child(self.metric_target(meter, index + 1, cx));
            if self.metric_hover == Some(index + 1) {
                tip = Some(&m.detail)
            }
        }
        if let Some(text) = tip.filter(|s| !s.is_empty())
            && self.modal.is_none()
        {
            bar = bar.relative().child(
                div()
                    .absolute()
                    .right_0()
                    .bottom(px(31.))
                    .w(px(380.))
                    .max_w_full()
                    .bg(self.c("elevated"))
                    .border_1()
                    .border_color(self.c("border"))
                    .rounded(px(7.))
                    .p(px(8.))
                    .text_color(self.c("text"))
                    .line_height(px(15.))
                    .child(text.clone()),
            );
        }
        bar
    }
}
impl Render for Client {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(windows)]
        self.drag.zones.borrow_mut().clear();
        self.viewport_width = w.viewport_size().width.into();
        self.maximized = w.is_maximized();
        self.viewport_height = w.viewport_size().height.into();
        let width = f32::from(w.viewport_size().width)
            - if self.sidebar { self.sidebar_width } else { 0. }
            - 12.;
        use nexssh_extensions::Dock;
        let dock = self.panel_dock();
        self.extension_bus.home = self.current().is_none() && dock!=Some(Dock::Workspace);
        self.extension_bus.empty_tabs = self.tabs.is_empty();
        self.extension_bus.terminal=self.current().is_some_and(|t|t.bucket.is_none() && t.pending_target.is_none());
        self.extension_bus.focused=w.is_window_active();
        self.extension_bus.page=self.modal.as_ref().filter(|m|matches!(m.kind,Kind::Settings)).map(|m|m.page);
        let full_bleed = self.extension_bus.home && self.extension_bus.tree(Slot::Home).is_some_and(|(_,ui)|ui.full_bleed);
        let mut pane = row()
            .mx(px(6.))
            .h_full()
            .min_w_0()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(self.c("surface"))
            .border_1()
            .border_color(self.c("border"))
            .rounded(px(10.))
            .when(full_bleed, |p| p.mx_0().rounded_none().border_0());
        if let Some(tab) = self.current() {
            if let Some(b) = &tab.bucket {
                let storage=self.bucket_view(b,cx);
                pane=pane.child(compose(Slot::Storage,storage,self,cx))
            } else if tab.pending_target.is_some() {
                let lang = if self.english { "en" } else { "ru" };
                pane = pane.child(
                    div()
                        .p_4()
                        .text_color(self.c("text-2"))
                        .child(i18n::tr("restore.pressEnter", lang)),
                )
            } else {
                let terminal=self.pane(
                    tab,
                    w.is_window_active() && self.focus.is_focused(w),
                    cx,
                );
                pane=pane.child(compose(Slot::Terminal,terminal,self,cx));
            }
        } else if dock != Some(Dock::Workspace) {
            let home = if self.extension_bus.replaces(Slot::Home) && !self.extension_bus.tree(Slot::Home).is_some_and(|(_,u)|u.contains_widget("original")) { div() } else { self.home(width, cx) };
            pane = pane.child(compose(Slot::Home, home, self, cx))
        }
        let pane = compose(Slot::Pane, pane, self, cx);
        let title = self.title(cx);
        let integrated = self.extension_bus.tree(Slot::Title).filter(|(_,tree)| tree.has_click("panel")).map(|(id,_)|id.to_owned());
        let body = div()
            .flex()
            .flex_col()
            .min_w_0()
            .flex_1()
            .h_full()
            .child(compose(Slot::Title, title, self, cx))
            .when_some(self.extension_bar(integrated.as_deref(), cx), |d, bar| d.child(bar))
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .pb(px(if full_bleed {0.} else {6.}))
                    .when(matches!(dock, Some(Dock::Left | Dock::Workspace)), |d| {
                        d.child(self.extension_view(cx))
                    })
                    .when(dock != Some(Dock::Workspace), |d| d.child(pane))
                    .when(dock == Some(Dock::Right), |d| {
                        d.child(self.extension_view(cx))
                    })
                    .when_some(self.files.as_ref(), |r, f| {
                        let files=self.drawer(f,width,cx);
                        r.child(compose(Slot::Files,files,self,cx))
                    }),
            )
            .when(dock == Some(Dock::Bottom), |d| {
                d.child(self.extension_view(cx))
            })
            .when_some(self.command_panel(cx), |r, p| r.child(compose(Slot::Commands,p,self,cx)))
            .when(
                self.current().is_some_and(|t| t.bucket.is_none()) && self.show_status,
                |r| {
                    let status = self.status(width > 760., cx).mx(px(6.));
                    r.child(compose(Slot::Status, status, self, cx))
                },
            );
        let mut root = row()
            .relative()
            .track_focus(&self.focus)
            .on_modifiers_changed(cx.listener(|v, _, w, cx| v.sync_keyboard(w, cx)))
            .capture_key_down(cx.listener(|v, e: &KeyDownEvent, w, cx| {
                if v.extension_key(e,w,cx){
                    cx.stop_propagation();
                    w.prevent_default();
                    return;
                }
                if let Some(m) = v.modal.as_mut().filter(|m| m.remote_qr) {
                    if e.keystroke.key == "escape" {
                        m.remote_qr = false;
                        cx.notify();
                    }
                    cx.stop_propagation();
                    w.prevent_default();
                    return;
                }
                v.hide_secret(w, cx);
                v.sync_keyboard(w, cx);
                if e.keystroke.key == "escape"
                    && v.tab_drag.as_ref().and_then(WeakEntity::upgrade).is_some()
                    && cx.stop_active_drag(w)
                {
                    v.tab_drag = None;
                    cx.stop_propagation();
                    w.prevent_default();
                    return;
                }
                v.key(e, w, cx);
            }))
            .size_full()
            .bg(self.c("frame"))
            .text_color(self.c("text"))
            .text_size(px(13.))
            .font_family("Segoe UI Variable")
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _w, cx| {
                #[cfg(windows)]
                v.drag_file(e, _w, cx);
                if v.add_hover {
                    let x = f32::from(e.position.x);
                    let bottom = v.viewport_height - f32::from(e.position.y);
                    if !v.sidebar
                        || v.modal.is_some()
                        || x < 10.
                        || x > v.sidebar_width - 42.
                        || !(8.0..=86.).contains(&bottom)
                    {
                        v.add_hover = false;
                        cx.notify()
                    }
                }
                if let Some((y, height)) = v.resize_commands
                    && e.dragging()
                {
                    let available = v.commands_space();
                    let next = height + y - f32::from(e.position.y);
                    v.commands_collapsed = false;
                    v.commands_fraction =
                        next.clamp(128., (available - 120.).max(128.)) / available;
                    cx.notify()
                }
                if let Some((x, width)) = v.resize_files
                    && e.dragging()
                {
                    v.files_width = (width + x - f32::from(e.position.x)).clamp(300., 640.);
                    cx.notify()
                }
                if let Some((x, width)) = v.resize_from
                    && e.dragging()
                {
                    v.sidebar_width = (width + f32::from(e.position.x) - x).clamp(190., 380.);
                    cx.notify()
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    #[cfg(windows)]
                    {
                        v.drag.origin = None;
                    }
                    v.end_transcript(cx);
                    v.resize_commands = None;
                    if v.resize_from.take().is_some() || v.resize_files.take().is_some() {
                        v.save()
                    }
                }),
            );
        if !matches!(self.modal.as_ref().map(|m| &m.kind), Some(Kind::Settings)) {
            if self.sidebar {
                let side = if self.extension_bus.replaces(Slot::Sidebar) && !self.extension_bus.tree(Slot::Sidebar).is_some_and(|(_,u)|u.contains_widget("original")) { div() } else { self.side(cx) };
                root = root.child(compose(Slot::Sidebar, side, self, cx))
            }
            root = root.child(compose(Slot::Body, body, self, cx));
        }
        if let Some(m) = &self.modal {
            root = root.child(self.extension_overlay(m, cx));
            if let Some(popup) = &m.pick {
                root = root.child(self.popup(popup, w, cx))
            }
            if m.remote_qr {
                root = root.child(self.remote_qr_overlay(cx));
            }
        }
        root
    }
}
