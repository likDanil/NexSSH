use super::*;
use gpui::prelude::*;
pub struct Panel {
    pub hidden: bool,
    pub collapsed: bool,
    pub fraction: f32,
    pub dragging: bool,
    scroll: ScrollHandle,
    paused: bool,
    anchor: usize,
    end: usize,
    snapshot: Option<SharedString>,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            hidden: false,
            collapsed: false,
            fraction: 1. / 3.,
            dragging: false,
            paused: false,
            scroll: ScrollHandle::new(),
            anchor: 0,
            end: 0,
            snapshot: None,
        }
    }
}
impl Panel {
    fn range(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.end)..self.anchor.max(self.end)
    }
    fn bottom(&self) -> bool {
        self.scroll.max_offset().height + self.scroll.offset().y <= px(2.)
    }
    fn selected(&self) -> Option<&str> {
        self.snapshot
            .as_ref()?
            .get(self.range())
            .filter(|s| !s.is_empty())
    }
}
impl Client {
    fn panel_mut(&mut self) -> Option<&mut Panel> {
        self.tabs
            .iter_mut()
            .find(|t| Some(t.id) == self.active)
            .map(|t| &mut t.panel)
    }
    pub fn copy_transcript(&self, cx: &mut Context<Self>) -> bool {
        if let Some(text) = self.current().and_then(|t| t.panel.selected()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            true
        } else {
            false
        }
    }
    pub fn clear_transcript(&mut self) {
        if let Some(p) = self.panel_mut() {
            p.snapshot = None;
            p.dragging = false;
            p.anchor = 0;
            p.end = 0
        }
    }
    pub fn end_transcript(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.panel_mut()
            && p.dragging
        {
            p.dragging = false;
            if p.range().is_empty() {
                p.snapshot = None
            }
            if self.copy_select {
                self.copy_transcript(cx);
            }
            cx.notify()
        }
    }
    pub fn transcript(&self, text: String, cx: &mut Context<Self>) -> Div {
        let t = self.current().unwrap();
        let id = t.id;
        let p = &t.panel;
        let actual: SharedString = text.into();
        let content = p.snapshot.clone().unwrap_or_else(|| actual.clone());
        let style = HighlightStyle {
            background_color: Some(rgba(0x508de58f).into()),
            ..Default::default()
        };
        let styled = StyledText::new(content.clone())
            .with_highlights((!p.range().is_empty()).then(|| (p.range(), style)));
        let shape = styled.layout().clone();
        let moving = shape.clone();
        if !p.paused && p.snapshot.is_none() {
            p.scroll.scroll_to_bottom()
        }
        let arrow = p.paused || p.snapshot.as_ref().is_some_and(|s| s != &actual);
        let area = div()
            .id(("transcript", id))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&p.scroll)
            .cursor_text()
            .px_3()
            .pb_2()
            .font_family(self.terminal_font.clone())
            .text_size(px((self.font - 2.).max(6.)))
            .line_height(px(((self.font - 2.).max(6.) * self.line_height).ceil()))
            .child(div().w_full().child(styled))
            .on_scroll_wheel(cx.listener(move |v, e: &ScrollWheelEvent, w, cx| {
                if let Some(p) = v.panel_mut() {
                    p.paused = true;
                    let down = e.delta.pixel_delta(px(18.)).y < px(0.);
                    cx.on_next_frame(w, move |v, _, cx| {
                        if v.active == Some(id)
                            && let Some(p) = v.panel_mut()
                        {
                            p.paused = !p.bottom();
                            if down && !p.paused && !p.dragging {
                                v.clear_transcript();
                            }
                            cx.notify()
                        }
                    });
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    w.focus(&v.focus);
                    if let Some(p) = v.panel_mut() {
                        let i = shape
                            .index_for_position(e.position)
                            .unwrap_or_else(|i| i)
                            .min(content.len());
                        p.anchor = i;
                        p.end = i;
                        p.snapshot = Some(content.clone());
                        p.dragging = true;
                    }
                    cx.notify()
                }),
            )
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                if e.dragging()
                    && let Some(p) = v.panel_mut()
                    && p.dragging
                {
                    p.end = moving
                        .index_for_position(e.position)
                        .unwrap_or_else(|i| i)
                        .min(moving.len());
                    cx.notify()
                }
            }));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(area)
            .when(arrow, |r| {
                r.child(
                    self.btn("ai-follow", "", "↓", cx, |v, _, cx| {
                        v.clear_transcript();
                        if let Some(p) = v.panel_mut() {
                            p.paused = false;
                            p.scroll.scroll_to_bottom()
                        }
                        cx.notify()
                    })
                    .absolute()
                    .right_3()
                    .bottom_2()
                    .bg(self.c("elevated"))
                    .rounded_full(),
                )
            })
    }
}
