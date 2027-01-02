//! Immediate drawing for trusted Stable DLLs. No GPUI objects cross this boundary.
use super::*;
use nexssh_extensions::{
    Ui,
    paint::{Op, PaintEntry, RawFrame, Run},
};
use std::{cell::Cell, rc::Rc, sync::LazyLock, time::Instant};

pub(super) struct Grid<'a> {
    pub style: &'a GridStyle,
    pub cells: &'a [TerminalCell],
    pub cursor: Option<(i32, i32)>,
    pub session: u64,
}

fn valid(ops: &[Op], strings: &[u8], runs: usize) -> bool {
    let mut draw = false;
    let mut text_budget = 32768usize;
    for op in ops {
        if ![op.x, op.y, op.a, op.b, op.size]
            .iter()
            .all(|n| n.is_finite() && n.abs() <= 65536.)
        {
            return false;
        }
        match op.kind {
            1 if op.a > 0. && op.b > 0. && op.size >= 0. => {}
            2 if (0.25..=256.).contains(&op.size) => {}
            3 if (1.0..=512.).contains(&op.size) => {
                let start = op.index as usize;
                let len = op.aux as usize;
                if len > text_budget
                    || !strings
                        .get(start..start.saturating_add(len))
                        .is_some_and(|s| std::str::from_utf8(s).is_ok())
                {
                    return false;
                }
                text_budget -= len;
            }
            4 if (op.index as usize) < runs => {}
            5 => continue,
            _ => return false,
        }
        draw = true;
    }
    draw
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint(
    entry: PaintEntry,
    id: &str,
    data: &str,
    grid: Option<Grid<'_>>,
    focused: bool,
    bounds: Bounds<Pixels>,
    w: &mut Window,
    cx: &mut App,
) -> bool {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return false;
    }
    let cells = grid.as_ref().map_or(&[][..], |g| g.cells);
    if cells.len() > 32768 {
        return false;
    }
    let runs: Vec<_> = cells
        .iter()
        .map(|c| Run {
            row: c.row,
            column: c.col,
            span: c.span,
            shape: c.shape,
            foreground: c.foreground.0,
            background: c.background.0,
            flags: u32::from(c.bold) | (u32::from(c.underline) << 1),
        })
        .collect();
    let mut ops = vec![
        Op::default();
        if grid.is_some() {
            1024 + runs.len() * 2
        } else {
            4096
        }
    ];
    let mut strings = vec![0u8; 16384];
    let (cursor_row, cursor_column) = grid.as_ref().and_then(|g| g.cursor).unwrap_or((-1, -1));
    let frame = RawFrame {
        bytes: std::mem::size_of::<RawFrame>() as u32,
        width: bounds.size.width.into(),
        height: bounds.size.height.into(),
        scale: w.scale_factor(),
        time_ms: START.elapsed().as_millis() as u64,
        cell_width: grid.as_ref().map_or(0., |g| g.style.cw),
        cell_height: grid.as_ref().map_or(0., |g| g.style.ch),
        cursor_row,
        cursor_column,
        id: id.as_ptr(),
        id_len: id.len(),
        data: data.as_ptr(),
        data_len: data.len(),
        runs: runs.as_ptr(),
        run_count: runs.len(),
        ops: ops.as_mut_ptr(),
        capacity: ops.len(),
        strings: strings.as_mut_ptr(),
        string_capacity: strings.len(),
        session: grid.as_ref().map_or(0, |g| g.session),
        focused: focused.into(),
    };
    // SAFETY: the DLL stays pinned. No host lock is held. All buffers live until return.
    let count = unsafe { entry(&frame) };
    let Some(ops) = ops.get(..count) else {
        return false;
    };
    if !valid(ops, &strings, runs.len()) {
        return false;
    }
    let mut redraw = false;
    w.with_content_mask(Some(ContentMask { bounds }), |w| {
        for op in ops {
            let at = bounds.origin + point(px(op.x), px(op.y));
            match op.kind {
                1 => {
                    let mut q = fill(Bounds::new(at, size(px(op.a), px(op.b))), rgba(op.color));
                    q.corner_radii = px(op.size.min(op.a.min(op.b) / 2.)).into();
                    w.paint_quad(q);
                }
                2 => {
                    let mut p = PathBuilder::stroke(px(op.size));
                    p.move_to(at);
                    p.line_to(bounds.origin + point(px(op.a), px(op.b)));
                    if let Ok(path) = p.build() {
                        w.paint_path(path, rgba(op.color));
                    }
                }
                3 => {
                    let start = op.index as usize;
                    let Ok(text) = std::str::from_utf8(&strings[start..start + op.aux as usize])
                    else {
                        continue;
                    };
                    if text.is_empty() {
                        continue;
                    }
                    let run = TextRun {
                        len: text.len(),
                        font: font("Segoe UI"),
                        color: rgba(op.color).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = w.text_system().shape_line(
                        text.to_owned().into(),
                        px(op.size),
                        &[run],
                        None,
                    );
                    let _ = line.paint(at, px(op.size * 1.3), w, cx);
                }
                4 => {
                    if let Some(g) = &grid {
                        let mut cell = cells[op.index as usize].clone();
                        cell.row = 0;
                        cell.col = 0;
                        cell.foreground.0 = op.color & 0xFFFFFF;
                        cell.background.0 = op.aux & 0xFFFFFF;
                        paint_cell(cell, at, g.style, w, cx);
                    }
                }
                5 => redraw = true,
                _ => {}
            }
        }
    });
    if redraw && w.is_window_active() {
        w.request_animation_frame();
    }
    true
}

#[derive(Clone)]
struct Target {
    owner: String,
    id: String,
    origin: Rc<Cell<Point<Pixels>>>,
}
impl Target {
    fn send(
        &self,
        v: &mut Client,
        kind: &str,
        input: String,
        w: &mut Window,
        cx: &mut Context<Client>,
    ) {
        if v.extension_bus.suspended
            || v.modal.is_some()
            || !v.extension_bus.painters.contains_key(&self.owner)
        {
            return;
        }
        let key = format!("canvas:{}:{kind}", self.id);
        if kind == "drag"
            && let Some((id, last, payload)) = v.extension_bus.interactions.back_mut()
            && *id == self.owner
            && *last == key
        {
            *payload = input;
            return;
        }
        v.dispatch_extension(&self.owner, &key, input, w, cx);
    }
    fn pointer(
        &self,
        v: &mut Client,
        kind: &str,
        pos: Point<Pixels>,
        delta: f32,
        w: &mut Window,
        cx: &mut Context<Client>,
    ) {
        let p = pos - self.origin.get();
        self.send(
            v,
            kind,
            serde_json::json!({"x":f32::from(p.x),"y":f32::from(p.y),"delta":delta}).to_string(),
            w,
            cx,
        )
    }
}

impl Client {
    pub(crate) fn ui_canvas(&self, owner: &str, n: &Ui, cx: &mut Context<Self>) -> Div {
        let Some(entry) = self.extension_bus.painters.get(owner).copied() else {
            return div();
        };
        let target = Target {
            owner: owner.to_owned(),
            id: n.canvas_id.clone(),
            origin: Rc::new(Cell::new(Point::default())),
        };
        let active = self
            .extension_bus
            .canvas_focus
            .as_ref()
            .filter(|(o, id, _)| o == owner && *id == n.canvas_id)
            .map(|(_, _, f)| f.clone());
        let tracked = active.clone();
        let data = n.canvas_data.clone();
        let output = target.clone();
        let mut d = div().size_full().overflow_hidden().child(
            canvas(
                |_, _, _| {},
                move |bounds, _, w, cx| {
                    output.origin.set(bounds.origin);
                    let focused = tracked.as_ref().is_some_and(|f| f.is_focused(w));
                    paint(entry, &output.id, &data, None, focused, bounds, w, cx);
                },
            )
            .size_full(),
        );
        if !n.interactive {
            return d;
        }
        if let Some(handle) = active {
            d = d.track_focus(&handle);
        }
        let down = target.clone();
        let up = target.clone();
        let drag = target.clone();
        let scroll = target.clone();
        let right = target.clone();
        let keys = n.keys.clone();
        d.cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    if v.modal.is_some() || v.extension_bus.suspended {
                        return;
                    }
                    let f = cx.focus_handle();
                    w.focus(&f);
                    v.extension_bus.canvas_focus = Some((down.owner.clone(), down.id.clone(), f));
                    down.pointer(v, "down", e.position, 0., w, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseUpEvent, w, cx| {
                    up.pointer(v, "up", e.position, 0., w, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    right.pointer(v, "right", e.position, 0., w, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, w, cx| {
                if e.dragging()
                    && v.extension_bus
                        .canvas_focus
                        .as_ref()
                        .is_some_and(|(o, id, f)| {
                            *o == drag.owner && *id == drag.id && f.is_focused(w)
                        })
                {
                    drag.pointer(v, "drag", e.position, 0., w, cx);
                }
            }))
            .on_scroll_wheel(cx.listener(move |v, e: &ScrollWheelEvent, w, cx| {
                scroll.pointer(
                    v,
                    "scroll",
                    e.position,
                    e.delta.pixel_delta(px(24.)).y.into(),
                    w,
                    cx,
                );
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |v, e: &KeyDownEvent, w, cx| {
                if !v
                    .extension_bus
                    .canvas_focus
                    .as_ref()
                    .is_some_and(|(o, id, f)| {
                        *o == target.owner && *id == target.id && f.is_focused(w)
                    })
                {
                    return;
                }
                let k = &e.keystroke;
                if k.key == "escape" {
                    w.focus(&v.focus);
                    cx.notify();
                    return;
                }
                if !k.modifiers.control
                    && !k.modifiers.alt
                    && !k.modifiers.platform
                    && keys.contains(&k.key)
                {
                    target.send(v, "key", k.key.clone(), w, cx);
                    cx.stop_propagation();
                    w.prevent_default();
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Op, valid};
    #[test]
    fn rejects_invalid_drawing_before_paint() {
        let mut op = Op {
            kind: 4,
            ..Default::default()
        };
        assert!(!valid(&[op], &[], 0));
        assert!(valid(&[op], &[], 1));
        op.x = f32::NAN;
        assert!(!valid(&[op], &[], 1));
        let text = Op {
            kind: 3,
            size: 14.,
            aux: 2,
            ..Default::default()
        };
        assert!(!valid(&[text], &[0], 0));
        assert!(!valid(&[text], &[255, 255], 0));
        assert!(valid(&[text], b"ok", 0));
    }
}
