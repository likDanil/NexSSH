use super::*;
mod stable_canvas;
use dialogs::Kind;
use gpui::prelude::*;
use terminal::{PALETTES, TerminalCell};

struct GridStyle {
    cw: f32,
    ch: f32,
    font_size: f32,
    family: SharedString,
    bg: u32,
}
fn paint_cell(
    c: TerminalCell,
    origin: Point<Pixels>,
    style: &GridStyle,
    w: &mut Window,
    cx: &mut App,
) {
    let GridStyle {
        cw,
        ch,
        font_size,
        ref family,
        bg,
    } = *style;
    let at = origin + point(px(c.col as f32 * cw), px(c.row as f32 * ch));
    let width = cw * c.span as f32;
    let rect = |w: &mut Window, x: f32, y: f32, dx: f32, dy: f32, color: u32| {
        w.paint_quad(fill(
            Bounds::new(at + point(px(x), px(y)), size(px(dx), px(dy))),
            rgb(color),
        ))
    };
    if c.background.0 != bg {
        rect(w, 0., 0., width, ch, c.background.0)
    }
    let fg = c.foreground.0;
    if c.underline {
        rect(w, 0., ch - 2., width, 1., fg)
    }
    if (1..=15).contains(&c.shape) {
        let x = (width / 2.).floor();
        let y = (ch / 2.).floor();
        if c.shape & 1 != 0 {
            rect(w, 0., y, x + 1., 1., fg)
        }
        if c.shape & 2 != 0 {
            rect(w, x, y, width - x, 1., fg)
        }
        if c.shape & 4 != 0 {
            rect(w, x, 0., 1., y + 1., fg)
        }
        if c.shape & 8 != 0 {
            rect(w, x, y, 1., ch - y, fg)
        }
        return;
    }
    match c.shape {
        16 => return rect(w, 0., 0., width, ch, fg),
        17 => return rect(w, 0., 0., width, ch / 2., fg),
        18 => return rect(w, 0., ch / 2., width, ch / 2., fg),
        19 => return rect(w, 0., 0., width / 2., ch, fg),
        20 => return rect(w, width / 2., 0., width / 2., ch, fg),
        _ => {}
    }
    let mut face = font(family.clone());
    if c.bold {
        face.weight = FontWeight::BOLD;
    }
    let run = TextRun {
        len: c.text.len(),
        font: face,
        color: rgb(fg).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = w
        .text_system()
        .shape_line(c.text.into(), px(font_size), &[run], Some(px(cw)));
    let _ = line.paint(at, px(ch), w, cx);
}
impl Client {
    fn start_selection_drag(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // The pointer can stop moving over the tab bar or below the last row.
        // Dropping the task on release or tab change stops the repeat.
        self.selection_drag = Some(cx.spawn_in(w, async move |view, cx| {
            loop {
                Timer::after(Duration::from_millis(40)).await;
                let keep_dragging = view.update_in(cx, |v, w, cx| {
                    if !w.is_window_active() || v.modal.is_some() {
                        v.selection_drag = None;
                        return false;
                    }
                    if !w.modifiers().control {
                        let (row, col) = v.coords(w.mouse_position());
                        if let Some(tab) = v.current()
                            && tab.term.lock().unwrap().autoscroll_selection(row, col)
                        {
                            cx.notify();
                        }
                    }
                    true
                });
                if !matches!(keep_dragging, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn end_selection_drag(&mut self, cx: &mut Context<Self>) {
        if self.selection_drag.take().is_some()
            && self.copy_select
            && let Some(t) = self.current()
        {
            let text = t.term.lock().unwrap().selected();
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
        }
    }

    fn metrics(&self) -> (f32, f32) {
        (
            (self.font * 0.6).round(),
            (self.font * self.line_height).ceil(),
        )
    }
    fn coords(&self, p: Point<Pixels>) -> (i32, i32) {
        let d = p - self.grid.get().origin;
        let (cw, ch) = self.metrics();
        (
            (f32::from(d.y) / ch).floor() as i32,
            (f32::from(d.x) / cw).floor() as i32,
        )
    }
    pub(crate) fn pane(&self, tab: &Tab, focused: bool, cx: &mut Context<Self>) -> Div {
        let (cw, ch) = self.metrics();
        let font_size = self.font;
        let family: SharedString = self.terminal_font.clone().into();
        let theme = self.theme;
        let mut palette = PALETTES[theme];
        let mut cursor = self.options.text("cursorStyle");
        if let Some((_, style)) = self.extension_bus.tree(nexssh_extensions::Slot::Terminal) {
            for (dst, src) in palette.iter_mut().zip(&style.palette) { *dst = *src; }
            if !style.cursor.is_empty() { cursor = style.cursor.as_str(); }
        }
        let painter=self.extension_bus.tree(nexssh_extensions::Slot::Terminal).and_then(|(owner,ui)|{
            if !ui.paint_terminal{return None;}
            self.extension_bus.painters.get(owner).map(|entry|(*entry,ui.canvas_data.clone()))
        });
        let term = tab.term.clone();
        let id = tab.id;
        let core = self.core.clone();
        let grid = self.grid.clone();
        let highlight = self.highlight;
        let highlight_colors = highlight::KINDS.map(|kind| {
            let hex = self.options.value["highlightColors"][kind]
                .as_str()
                .unwrap_or_default();
            terminal::Color(
                u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(palette[1]),
            )
        });
        let show_cursor = !self.options.boolean("cursorBlink") || self.cursor_visible;
        let (offset, width, height) = match cursor {
            "underline" => (ch - 2., cw, 2.),
            "block" => (0., cw, ch),
            _ => (0., 2., ch),
        };
        let smoke = self.smoke && !self.checking;
        let tx = self.tx.clone();
        let element = canvas(
            |_, _, _| (),
            move |bounds, _, w, cx| {
                grid.set(bounds);
                let cols = ((f32::from(bounds.size.width) / cw) as u16).max(2);
                let rows = ((f32::from(bounds.size.height) / ch) as u16).max(1);
                let mut t = term.lock().unwrap();
                if t.resize(rows, cols) {
                    let _ = core
                        .sessions
                        .resize(id, PtySize::new(cols.into(), rows.into()));
                }
                t.set_theme(theme as i32);
                t.highlighting = highlight;
                t.highlight_colors = highlight_colors;
                let screen = t.parser.screen();
                let cursor = (!screen.hide_cursor() && screen.scrollback() == 0)
                    .then(|| screen.cursor_position());
                let ready = smoke
                    && screen
                        .contents()
                        .lines()
                        .any(|line| line.trim() == "gpui74");
                let cells = t.frame_with_palette(palette);
                drop(t);
                let style = GridStyle {
                    cw,
                    ch,
                    font_size,
                    family,
                    bg: palette[0],
                };
                let custom=painter.as_ref().is_some_and(|(entry,data)|{
                    let grid=stable_canvas::Grid{style:&style,cells:&cells,cursor:cursor.filter(|_|show_cursor).map(|(r,c)|(r as i32,c as i32)),session:id};
                    stable_canvas::paint(*entry,"terminal",data,Some(grid),focused,bounds,w,cx)
                });
                if !custom {
                    for c in cells {paint_cell(c,bounds.origin,&style,w,cx);}
                }
                if !custom && show_cursor && let Some((r, c)) = cursor {
                    w.paint_quad(fill(
                        Bounds::new(
                            bounds.origin + point(px(c as f32 * cw), px(r as f32 * ch + offset)),
                            size(px(width), px(height)),
                        ),
                        Hsla::from(rgb(palette[1])).opacity(if width == cw && height == ch {
                            0.56
                        } else {
                            1.
                        }),
                    ));
                }
                if ready {
                    let _ = tx.try_send(Message::CheckUi);
                }
            },
        )
        .size_full();
        div()
            .relative()
            .size_full()
            .min_w_0()
            .flex_1()
            .bg(rgb(palette[0]))
            .px(px(16.))
            .pt(px(13.))
            .pb(px(11.))
            .overflow_hidden()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, w, cx| {
                    v.blur_ai();
                    v.clear_transcript();
                    w.focus(&v.focus);
                    v.selection_drag = None;
                    let (row, col) = v.coords(e.position);
                    if let Some(t) = v.current() {
                        let mut t = t.term.lock().unwrap();
                        if e.modifiers.control {
                            if let Some(c) = t.frame().iter().find(|c| {
                                c.row == row
                                    && c.col <= col
                                    && col < c.col + c.span
                                    && !c.link.is_empty()
                            }) {
                                cx.open_url(&c.link)
                            }
                        } else {
                            t.select(row, col, true);
                            drop(t);
                            v.start_selection_drag(w, cx);
                        }
                    }
                    cx.notify()
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| v.end_selection_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| v.end_selection_drag(cx)),
            )
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                if !e.dragging() {
                    v.selection_drag = None;
                } else if v.selection_drag.is_some() && !e.modifiers.control {
                    let (row, col) = v.coords(e.position);
                    if let Some(tab) = v.current()
                        && tab.term.lock().unwrap().select(row, col, false)
                    {
                        cx.notify()
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|v, e: &MouseDownEvent, w, cx| {
                    if !v.options.boolean("rightClickPaste") {
                        v.dialog(Kind::Session, w, cx);
                        v.modal.as_mut().unwrap().anchor = Some(e.position);
                        return;
                    }
                    let selection = v
                        .current()
                        .map(|t| t.term.lock().unwrap().selected())
                        .unwrap_or_default();
                    if selection.is_empty() {
                        v.paste(w, cx)
                    } else {
                        cx.write_to_clipboard(ClipboardItem::new_string(selection))
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(move |v, e: &ScrollWheelEvent, _, cx| {
                if let Some(tab) = v.current() {
                    let delta = f32::from(e.delta.pixel_delta(px(ch * 3.)).y);
                    if delta != 0. {
                        let lines = (delta / ch).abs().ceil() as i32 * delta.signum() as i32;
                        let mut t = tab.term.lock().unwrap();
                        if v.selection_drag.is_some() {
                            let (row, col) = v.coords(e.position);
                            t.scroll_selection(lines, row, col);
                        } else {
                            t.scroll(lines);
                        }
                        cx.notify()
                    }
                }
            }))
            .child(element)
            .when(focused, |d| {
                d.when_some(self.password_hint(tab, cw, ch), |d, h| d.child(h))
            })
    }
    pub fn paste(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            return;
        };
        let Some(tab) = self.current() else { return };
        let mode = self.options.text("pasteWarning");
        if text.contains(['\n', '\r'])
            && (mode == "always"
                || mode == "auto" && !tab.term.lock().unwrap().parser.screen().bracketed_paste())
        {
            self.dialog(Kind::Paste(tab.id, text), w, cx);
            return;
        }
        let data = tab.term.lock().unwrap().paste(&text);
        self.send(tab.id, data, cx)
    }
    pub fn send(&mut self, id: SessionId, data: Vec<u8>, cx: &mut Context<Self>) {
        if data.is_empty() {
            return;
        }
        self.blur_ai();
        self.clear_transcript();
        self.user_input(id);
        if let Some(t) = self.tabs.iter().find(|t| t.id == id) {
            t.term.lock().unwrap().follow_output();
        }
        if let Err(e) = self.core.sessions.write(id, data) {
            self.notice = e.to_string()
        }
        cx.notify()
    }
    pub fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        if self.modal.is_none()
            && self.focus.is_focused(w)
            && m.control
            && k.key == "c"
            && !self.integration.hidden
            && !self.commands_collapsed
            && self.copy_transcript(cx)
        {
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        if self.modal.is_none()
            && self.focus.is_focused(w)
            && m.control
            && !m.shift
            && k.key == "f"
            && !self.integration.hidden
            && !self.commands_collapsed
            && self.current().is_some_and(|t| t.panel.focused)
        {
            cx.stop_propagation();
            w.prevent_default();
            self.start_find_ai(w, cx);
            return;
        }
        if self.find_key(k, w, cx) {
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        if self.popup_key(k, w, cx) {
            cx.stop_propagation();
            return;
        }
        if self.quick_key(k, w, cx) {
            cx.stop_propagation();
            return;
        }
        if self.modal.is_some() {
            if k.key == "escape" {
                cx.stop_propagation();
                self.dismiss(w, cx)
            }
            return;
        }
        if self.files.is_some() && self.files_focus.is_focused(w) {
            self.file_key(k, w, cx);
            cx.stop_propagation();
            return;
        }
        if !self.focus.is_focused(w) {
            if k.key == "escape" {
                w.focus(&self.focus)
            }
            return;
        }
        cx.stop_propagation();
        if self.current().is_some_and(|t| t.pending_target.is_some())
            && (k.key == "enter" || m.control && m.shift && k.key == "r")
        {
            return self.resume_tab(w, cx);
        }
        if k.key == "enter"
            && let Some(p) = self
                .buckets
                .iter()
                .find(|p| self.picked.as_ref() == Some(&p.tag()))
                .cloned()
        {
            return self.open_bucket(p, m.control, w, cx);
        }
        if k.key == "enter"
            && let Some(s) = self.picked.as_ref().and_then(|id| self.core.store.get(id))
        {
            if !m.control
                && let Some(id) = self.preferred_tab(&s.id)
            {
                return self.switch_to_server_tab(id, w, cx);
            }
            return self.connect(Some(s), None, w, cx);
        }
        if k.key == "f11" {
            w.toggle_fullscreen();
            return;
        }
        if m.control {
            match k.key.as_str() {
                "t" if m.shift => return self.dialog(Kind::Quick, w, cx),
                "t" => return self.connect(None, None, w, cx),
                "," => return self.dialog(Kind::Settings, w, cx),
                "`" if m.shift => return self.connect(None, None, w, cx),
                digit if digit.len() == 1 && ("1"..="9").contains(&digit) => {
                    if let Some(t) = self.tabs.get((digit.as_bytes()[0] - b'1') as usize) {
                        self.select(Some(t.id), w, cx)
                    }
                    return;
                }
                "k" if m.shift
                    || self.active.is_none()
                    || self.options.boolean("ctrlKInTerminal") =>
                {
                    return self.dialog(Kind::Quick, w, cx);
                }
                "b" => {
                    self.sidebar = !self.sidebar;
                    self.save();
                    cx.notify();
                    return;
                }
                "tab" if !self.tabs.is_empty() => {
                    let n = self.tabs.len();
                    let i = self
                        .tabs
                        .iter()
                        .position(|t| Some(t.id) == self.active)
                        .unwrap_or(n - 1);
                    return self.select(
                        Some(self.tabs[(i + if m.shift { n - 1 } else { 1 }) % n].id),
                        w,
                        cx,
                    );
                }
                "=" | "+" | "-" | "0" => {
                    self.font = match k.key.as_str() {
                        "0" => 14.,
                        "-" => self.font - 1.,
                        _ => self.font + 1.,
                    }
                    .clamp(9., 28.);
                    self.save();
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        let Some(tab) = self.current() else { return };
        if let Some(b) = &tab.bucket {
            match k.key.as_str() {
                "w" if m.control => self.close(tab.id, w, cx),
                "f" if m.control => {
                    if let Some(input) = &b.input {
                        input.update(cx, |field, cx| field.focus(w, cx))
                    }
                }
                "f5" => self.refresh_bucket(w, cx),
                "enter" => self.s3_enter(w, cx),
                _ => {}
            }
            return;
        }
        if m.control && m.shift {
            match k.key.as_str() {
                "r" => {
                    self.retry(tab.id, false, w, cx);
                    cx.notify();
                    return;
                }
                "e" if tab.remote => {
                    if self.files.is_some() {
                        self.files = None
                    } else {
                        self.show_files()
                    }
                    cx.notify();
                    return;
                }
                "w" => return self.close(tab.id, w, cx),
                "v" => return self.paste(w, cx),
                "c" => {
                    let s = tab.term.lock().unwrap().selected();
                    if !s.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(s))
                    }
                    return;
                }
                "f" => return self.dialog(Kind::Search, w, cx),
                _ => {}
            }
        }
        if m.shift && matches!(k.key.as_str(), "pageup" | "pagedown") {
            tab.term
                .lock()
                .unwrap()
                .scroll(if k.key == "pageup" { 15 } else { -15 });
            cx.notify();
            return;
        }
        if m.shift && k.key == "insert" {
            return self.paste(w, cx);
        }
        if k.key == "enter" && matches!(tab.status, SessionStatus::Disconnected) {
            self.retry(tab.id, false, w, cx);
            cx.notify();
            return;
        }
        let app = tab
            .term
            .lock()
            .unwrap()
            .parser
            .screen()
            .application_cursor();
        let text = k
            .key_char
            .as_deref()
            .filter(|_| !m.control)
            .unwrap_or_else(|| {
                if k.key.chars().count() == 1 {
                    &k.key
                } else {
                    ""
                }
            });
        let data = terminal::encode_key(&k.key, text, m.control, m.alt, m.shift, app);
        self.send(tab.id, data, cx)
    }
}
