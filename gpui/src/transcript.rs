use super::*;
use gpui::prelude::*;
pub struct Panel {
    pub hidden: bool,
    pub collapsed: bool,
    pub fraction: f32,
    pub dragging: bool,
    pub focused: bool,
    pub status: FindStatus,
    pub finding: Option<SharedString>,
    browse: Option<(SharedString, usize)>,
    matches: Vec<std::ops::Range<usize>>,
    active: Option<std::ops::Range<usize>>,
    center: std::rc::Rc<std::cell::Cell<bool>>,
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
            focused: false,
            status: Default::default(),
            finding: None,
            matches: vec![],
            browse: None,
            active: None,
            center: Default::default(),
            scroll: ScrollHandle::new(),
            anchor: 0,
            end: 0,
            snapshot: None,
        }
    }
}
// Keep GPUI text shaping bounded even when the saved transcript has millions
// of characters. Pages end on a line boundary unless a line itself is huge.
fn page_before(text: &str, end: usize, lines: usize) -> usize {
    let lo = text.ceil_char_boundary(end.saturating_sub(8192));
    text[lo..end]
        .strip_suffix('\n')
        .unwrap_or(&text[lo..end])
        .rmatch_indices('\n')
        .nth(lines - 1)
        .map_or(lo, |(i, _)| lo + i + 1)
}
fn page_after(text: &str, start: usize, lines: usize) -> usize {
    let hi = text.floor_char_boundary((start + 8192).min(text.len()));
    text[start..hi]
        .match_indices('\n')
        .nth(lines - 1)
        .map_or(hi, |(i, _)| start + i + 1)
}
impl Panel {
    fn find(&mut self, query: &str, [case, word, regex]: [bool; 3], direction: i32) {
        let prior = self.status.index;
        self.status = Default::default();
        self.matches.clear();
        self.active = None;
        let Some(text) = &self.finding else { return };
        if query.is_empty() {
            return;
        }
        let mut expr = if regex {
            query.into()
        } else {
            regex::escape(query)
        };
        if word {
            expr = format!(r"\b(?:{expr})\b")
        }
        let Ok(pattern) = regex::RegexBuilder::new(&expr)
            .case_insensitive(!case)
            .size_limit(1024 * 1024)
            .build()
        else {
            self.status.invalid = true;
            return;
        };
        let wanted = if direction == 0 { 0 } else { prior + direction };
        let mut first = None;
        let mut last = None;
        for hit in pattern.find_iter(text.as_ref()).filter(|h| !h.is_empty()) {
            self.status.count += 1;
            if self.matches.len() < 512 {
                self.matches.push(hit.range());
            }
            first.get_or_insert(hit.range());
            last = Some(hit.range());
            if wanted == self.status.count {
                self.active = Some(hit.range());
            }
        }
        self.status.index = if wanted <= 0 {
            self.active = last;
            self.status.count
        } else if wanted > self.status.count && self.status.count > 0 {
            self.active = first;
            1
        } else {
            wanted.min(self.status.count)
        };
        if let Some(hit) = &self.active
            && !self.matches.contains(hit)
        {
            self.matches.push(hit.clone())
        }
        self.center.set(self.active.is_some());
    }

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
    pub fn blur_ai(&mut self) {
        if let Some(p) = self.panel_mut() {
            p.focused = false
        }
    }
    pub fn start_find_ai(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.command_text_for(true) else {
            return;
        };
        self.commands_collapsed = false;
        self.clear_transcript();
        if let Some(p) = self.panel_mut() {
            p.focused = true;
            p.browse = None;
            p.finding = Some(text.into());
        }
        self.dialog(dialogs::Kind::Search, w, cx);
        if let Some(m) = self.modal.as_mut() {
            m.ai_find = true;
            let hint = if self.english {
                "Search AI commands"
            } else {
                "Поиск в командах ИИ"
            };
            m.fields[0]
                .1
                .update(cx, |field, cx| field.set_placeholder(hint, w, cx));
        }
        cx.notify();
    }
    pub fn stop_find_ai(&mut self) {
        if let Some(p) = self.panel_mut() {
            p.finding = None;
            p.matches.clear();
            p.active = None;
            p.status = Default::default();
            p.center.set(false);
        }
    }
    pub fn find_ai(&mut self, q: &str, flags: [bool; 3], direction: i32, cx: &mut Context<Self>) {
        if let Some(p) = self.panel_mut() {
            p.snapshot = None;
            p.anchor = 0;
            p.end = 0;
            p.find(q, flags, direction);
            cx.notify()
        }
    }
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
    pub fn transcript(&self, text: SharedString, cx: &mut Context<Self>) -> Div {
        let t = self.current().unwrap();
        let id = t.id;
        let p = &t.panel;
        let (text, end) = p.browse.clone().unwrap_or_else(|| {
            let end = text.len();
            (text, end)
        });
        let (start, end) = if let Some(h) = &p.active {
            (
                page_before(&text, h.start, 48),
                page_after(&text, h.start, 48),
            )
        } else {
            (page_before(&text, end, 96), end)
        };
        let actual: SharedString = if start == 0 && end == text.len() {
            text.clone()
        } else {
            text[start..end].to_owned().into()
        };
        let previous = text.clone();
        let next = page_after(&text, end, 96);
        let content = p.snapshot.clone().unwrap_or_else(|| actual.clone());
        let style = HighlightStyle {
            background_color: Some(rgba(0x508de58f).into()),
            ..Default::default()
        };
        let mut highlights = vec![];
        if !p.range().is_empty() {
            highlights.push((p.range(), style));
        } else if p.finding.is_some() {
            for hit in &p.matches {
                if hit.start >= start && hit.start < end {
                    let color = if Some(hit) == p.active.as_ref() {
                        0xf4a424bb
                    } else {
                        0xe8c35460
                    };
                    highlights.push((
                        hit.start - start..hit.end.min(end) - start,
                        HighlightStyle {
                            background_color: Some(rgba(color).into()),
                            ..Default::default()
                        },
                    ))
                }
            }
        }
        let styled = StyledText::new(content.clone()).with_highlights(highlights);
        let shape = styled.layout().clone();
        let moving = shape.clone();
        let locate = shape.clone();
        let current = p.active.as_ref().map(|h| h.start.saturating_sub(start));
        let center = p.center.clone();
        let handle = p.scroll.clone();
        if !p.paused && p.browse.is_none() && p.snapshot.is_none() && p.finding.is_none() {
            p.scroll.scroll_to_bottom()
        }
        let arrow =
            p.browse.is_some() || p.paused || p.snapshot.as_ref().is_some_and(|s| s != &actual);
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
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, w, _| {
                        if let Some(index) = current
                            && center.replace(false)
                            && let Some(pos) = locate.position_for_index(index)
                        {
                            let b = handle.bounds();
                            let delta = b.origin.y + b.size.height * 0.45 - pos.y;
                            let off = handle.offset();
                            handle.set_offset(point(
                                off.x,
                                (off.y + delta).clamp(-handle.max_offset().height, px(0.)),
                            ));
                            w.on_next_frame(|w, _| w.refresh())
                        }
                    },
                )
                .h(px(1.)),
            )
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
                        p.focused = true;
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
            .when(p.finding.is_none() && start > 0, |r| {
                r.child(
                    self.btn(
                        "ai-prev",
                        "",
                        if self.english {
                            "↑ Earlier"
                        } else {
                            "↑ Ранее"
                        },
                        cx,
                        move |v, _, cx| {
                            v.clear_transcript();
                            if let Some(p) = v.panel_mut() {
                                p.browse = Some((previous.clone(), start));
                                p.paused = true;
                                p.scroll.scroll_to_bottom()
                            }
                            cx.notify()
                        },
                    )
                    .absolute()
                    .top_1()
                    .right_3()
                    .bg(self.c("elevated"))
                    .text_size(px(11.)),
                )
            })
            .when(p.finding.is_none() && end < text.len(), |r| {
                r.child(
                    self.btn(
                        "ai-next",
                        "",
                        if self.english {
                            "Later ↓"
                        } else {
                            "Далее ↓"
                        },
                        cx,
                        move |v, _, cx| {
                            v.clear_transcript();
                            if let Some(p) = v.panel_mut() {
                                p.browse = Some((text.clone(), next));
                                p.paused = true;
                                p.scroll.set_offset(point(px(0.), px(0.)));
                            }
                            cx.notify()
                        },
                    )
                    .absolute()
                    .bottom_2()
                    .right(px(53.))
                    .bg(self.c("elevated"))
                    .text_size(px(11.)),
                )
            })
            .when(arrow, |r| {
                r.child(
                    self.btn("ai-follow", "", "↓", cx, |v, _, cx| {
                        v.clear_transcript();
                        if let Some(p) = v.panel_mut() {
                            p.browse = None;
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

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn pages_preserve_all_lines_and_multibyte_boundaries() {
        let text = "строка 🦀\n".repeat(2000) + "конец";
        let mut end = text.len();
        let mut pieces = vec![];
        while end > 0 {
            let start = page_before(&text, end, 96);
            assert!(start < end);
            pieces.push(&text[start..end]);
            end = start;
        }
        pieces.reverse();
        assert_eq!(pieces.concat(), text);
        for s in [&text, "тест 🦀".repeat(4000).as_str()] {
            let mut start = 0;
            while start < s.len() {
                let next = page_after(s, start, 96);
                assert!(s.is_char_boundary(next) && next > start);
                start = next;
            }
        }
    }
    #[::core::prelude::v1::test]
    fn search_handles_cyrillic_navigation_and_invalid_patterns() {
        let mut p = Panel {
            finding: Some("Тест\ntest\nТЕСТ\nтесты".into()),
            ..Default::default()
        };
        p.find("тест", [false, true, false], 0);
        assert_eq!((p.status.count, p.status.index), (2, 2));
        p.find("тест", [false, true, false], 1);
        assert_eq!(p.status.index, 1);
        p.find("тест", [false, true, false], -1);
        assert_eq!(p.status.index, 2);
        p.find("Тест", [true, false, false], 0);
        assert_eq!(p.status.count, 1);
        p.find("[", [false, false, true], 0);
        assert!(p.status.invalid);
    }
}
