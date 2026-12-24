use super::*;
use gpui_component::{
    Sizable,
    scroll::{Scrollbar, ScrollbarShow},
};
use layout::icon;
use std::{cell::Cell, rc::Rc};

type Choose = Rc<dyn Fn(&mut Client, &str, &mut Window, &mut Context<Client>)>;
struct Menu {
    options: Vec<(String, String)>,
    selected: usize,
    focus: usize,
    scroll: ScrollHandle,
    choose: Choose,
}
pub(crate) struct Popup {
    anchor: Bounds<Pixels>,
    width: f32,
    content: Content,
}
enum Content {
    Menu(Menu),
    Color(Box<Picker>),
}

#[derive(Default, Clone)]
pub(crate) struct ColorValue {
    hex: String,
    digits: String,
    color: Rgba,
    hue: f32,
    saturation: f32,
    brightness: f32,
    red: i32,
    green: i32,
    blue: i32,
    hsl_s: f32,
    hsl_l: f32,
}
fn color_from_rgb(r: u8, g: u8, b: u8) -> Rgba {
    gpui::rgb(u32::from_be_bytes([0, r, g, b]))
}
include!("../../native/src/shared/color_math.rs");

struct Picker {
    key: String,
    label: String,
    value: ColorValue,
    fields: Vec<Entity<InputState>>,
}
const CHANNELS: [&str; 7] = ["HEX", "R", "G", "B", "H", "S", "L"];
fn values(c: &ColorValue) -> [String; 7] {
    [
        c.digits.clone(),
        c.red.to_string(),
        c.green.to_string(),
        c.blue.to_string(),
        c.hue.round().to_string(),
        c.hsl_s.round().to_string(),
        c.hsl_l.round().to_string(),
    ]
}
fn track(rect: &Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    let rect = rect.clone();
    canvas(move |bounds, _, _| rect.set(bounds), |_, _, _, _| {})
        .absolute()
        .inset_0()
}
fn grad(angle: f32, a: Rgba, b: Rgba) -> Background {
    linear_gradient(angle, linear_color_stop(a, 0.), linear_color_stop(b, 1.))
}
impl Client {
    pub(super) fn dropdown(
        &self,
        id: &str,
        value: &str,
        width: f32,
        options: Vec<(String, String)>,
        cx: &mut Context<Self>,
        choose: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let selected = options.iter().position(|(key, _)| key == value);
        let label = selected.map_or_else(|| value.to_owned(), |i| options[i].1.clone());
        let suggest = id.starts_with("suggest-") || id == "share-more";
        let symbol = if id == "share-more" {
            "plus"
        } else {
            "chevronDown"
        };
        let anchor = Rc::new(Cell::default());
        let choose: Choose = Rc::new(choose);
        row()
            .relative()
            .id(SharedString::from(id.to_string()))
            .flex_shrink_0()
            .cursor_pointer()
            .w(px(if suggest { 28. } else { width }))
            .h(px(32.))
            .rounded(px(7.))
            .border_1()
            .border_color(self.c("control-border"))
            .bg(self.c("input"))
            .when(!suggest, |r| {
                r.px(px(10.)).child(div().flex_1().truncate().child(label))
            })
            .when(suggest, |r| r.justify_center())
            .child(icon(symbol).size(px(13.)).text_color(self.c("text-2")))
            .child(track(&anchor))
            .on_click(cx.listener(move |v, _: &ClickEvent, w, cx| {
                cx.stop_propagation();
                if options.is_empty() {
                    return;
                }
                w.focus(&v.focus);
                let scroll = ScrollHandle::new();
                let focus = selected.unwrap_or(0);
                if focus >= 8 {
                    scroll.set_offset(point(px(0.), px(-30. * (focus - 4) as f32)))
                }
                let rect = anchor.get();
                v.modal.as_mut().unwrap().pick = Some(Popup {
                    anchor: rect,
                    width: options
                        .iter()
                        .map(|(_, label)| 36.0 + label.chars().count() as f32 * 7.5)
                        .fold(width, f32::max)
                        .min(540.),
                    content: Content::Menu(Menu {
                        options: options.clone(),
                        selected: selected.unwrap_or(usize::MAX),
                        focus,
                        scroll,
                        choose: choose.clone(),
                    }),
                });
                cx.notify()
            }))
    }

    fn close_popup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = self.modal.as_mut() {
            m.pick = None;
        }
        w.focus(&self.focus);
        cx.notify()
    }
    fn choose_item(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Popup {
            content: Content::Menu(menu),
            ..
        }) = self.modal.as_mut().and_then(|m| m.pick.take())
        else {
            return;
        };
        if let Some((value, _)) = menu.options.get(i) {
            (menu.choose)(self, value, w, cx)
        }
        cx.notify()
    }
    pub(crate) fn popup_key(
        &mut self,
        k: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(popup) = self.modal.as_mut().and_then(|m| m.pick.as_mut()) else {
            return false;
        };
        if k.key == "escape" {
            self.close_popup(w, cx);
            return true;
        }
        let Content::Menu(menu) = &mut popup.content else {
            return false;
        };
        let n = menu.options.len();
        match k.key.as_str() {
            "enter" | "space" => {
                let i = menu.focus;
                self.choose_item(i, w, cx);
                return true;
            }
            "up" => menu.focus = (menu.focus + n - 1) % n,
            "down" => menu.focus = (menu.focus + 1) % n,
            "home" => menu.focus = 0,
            "end" => menu.focus = n - 1,
            "tab" => {
                self.close_popup(w, cx);
                return true;
            }
            _ => return true,
        }
        menu.scroll.scroll_to_item(menu.focus);
        cx.notify();
        true
    }
    pub(crate) fn popup(&self, p: &Popup, w: &Window, cx: &mut Context<Self>) -> Div {
        let viewport = w.viewport_size();
        let max_y = f32::from(viewport.height) - 8.;
        let (height, body) = match &p.content {
            Content::Menu(menu) => {
                let height = (menu.options.len() as f32 * 30. + 12.).min(260.);
                let mut list = div()
                    .id("options-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&menu.scroll);
                for (i, (_, label)) in menu.options.iter().enumerate() {
                    list = list.child(
                        self.btn(format!("option-{i}"), "", label, cx, move |v, w, cx| {
                            v.choose_item(i, w, cx)
                        })
                        .w_full()
                        .h(px(30.))
                        .rounded(px(6.))
                        .when(i == menu.selected, |r| r.bg(self.c("active")))
                        .when(i == menu.focus && i != menu.selected, |r| {
                            r.bg(self.c("hover"))
                        }),
                    );
                }
                (
                    height,
                    div().p(px(5.)).rounded(px(10.)).child(list).when(
                        menu.options.len() > 8,
                        |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(6.))
                                    .bottom(px(6.))
                                    .right_0()
                                    .w(px(8.))
                                    .child(
                                        Scrollbar::vertical(&menu.scroll)
                                            .scrollbar_show(ScrollbarShow::Always),
                                    ),
                            )
                        },
                    ),
                )
            }
            Content::Color(c) => self.palette(c, cx),
        };
        let right = f32::from(p.anchor.right());
        let top = f32::from(p.anchor.top());
        let below = f32::from(p.anchor.bottom()) + 4.;
        let above = top - height - 6.;
        let y = if matches!(p.content, Content::Color(_)) && above >= 8.
            || below + height > max_y && top > max_y - below
        {
            above
        } else {
            below
        };
        let x = (right - p.width).clamp(8., (f32::from(viewport.width) - p.width - 8.).max(8.));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .child(div().absolute().inset_0().on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, w, cx| {
                    cx.stop_propagation();
                    v.close_popup(w, cx)
                }),
            ))
            .child(
                body.absolute()
                    .occlude()
                    .left(px(x))
                    .top(px(y.clamp(8., (max_y - height).max(8.))))
                    .w(px(p.width))
                    .h(px(height))
                    .bg(self.c("elevated"))
                    .border_1()
                    .border_color(self.c("border"))
                    .shadow_lg(),
            )
    }

    pub(super) fn color_button(
        &self,
        key: &str,
        label: &str,
        value: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let anchor = Rc::new(Cell::default());
        let key = key.to_owned();
        let label = label.to_owned();
        let value = parse(value).unwrap_or_default();
        div()
            .relative()
            .id(SharedString::from(key.clone()))
            .w(px(56.))
            .h(px(26.))
            .rounded(px(8.))
            .border_1()
            .border_color(self.c("control-border"))
            .bg(self.c("bg"))
            .p(px(1.))
            .child(div().size_full().rounded(px(6.)).bg(value.color))
            .child(track(&anchor))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(move |v, _: &ClickEvent, w, cx| {
                        w.focus(&v.focus);
                        let fields = values(&value)
                            .into_iter()
                            .enumerate()
                            .map(|(i, text)| {
                                let field = cx.new(|cx| InputState::new(w, cx).default_value(text));
                                cx.subscribe_in(
                                    &field,
                                    w,
                                    move |v, input, event: &InputEvent, w, cx| {
                                        if !matches!(
                                            event,
                                            InputEvent::Blur | InputEvent::PressEnter { .. }
                                        ) {
                                            return;
                                        }
                                        let Some(p) = v.picker() else { return };
                                        if p.fields[i] != *input {
                                            return;
                                        }
                                        let text = input.read(cx).value();
                                        if text == values(&p.value)[i] {
                                            return;
                                        }
                                        let next = if i == 0 {
                                            parse(&text).unwrap_or_else(|| p.value.clone())
                                        } else {
                                            channel(p.value.clone(), CHANNELS[i], &text)
                                        };
                                        v.paint_color(next, w, cx)
                                    },
                                )
                                .detach();
                                field
                            })
                            .collect();
                        v.modal.as_mut().unwrap().pick = Some(Popup {
                            anchor: anchor.get(),
                            width: 500.,
                            content: Content::Color(Box::new(Picker {
                                key: key.clone(),
                                label: label.clone(),
                                value: value.clone(),
                                fields,
                            })),
                        });
                        cx.notify()
                    }))
            })
    }
    fn picker(&self) -> Option<&Picker> {
        match &self.modal.as_ref()?.pick.as_ref()?.content {
            Content::Color(p) => Some(p),
            _ => None,
        }
    }
    fn paint_color(&mut self, next: ColorValue, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Popup {
            content: Content::Color(p),
            ..
        }) = self.modal.as_mut().and_then(|m| m.pick.as_mut())
        else {
            return;
        };
        for (f, s) in p.fields.iter().zip(values(&next)) {
            if f.read(cx).value() != s {
                f.update(cx, |field, cx| field.set_value(s, w, cx))
            }
        }
        let changed = next.hex != p.value.hex;
        p.value = next;
        if changed {
            self.options.value["highlightColors"][p.key.trim_start_matches("highlightColors.")] =
                p.value.hex.clone().into();
            self.save()
        }
        cx.notify()
    }
    fn sample(
        &mut self,
        hue: bool,
        at: Point<Pixels>,
        rect: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.picker().map(|p| &p.value) else {
            return;
        };
        let x = (f32::from(at.x - rect.left()) / 230.).clamp(0., 1.);
        let y = (f32::from(at.y - rect.top()) / 196.).clamp(0., 1.);
        let next = if hue {
            hsv(x * 359.99, c.saturation, c.brightness)
        } else {
            hsv(c.hue, x * 100., (1. - y) * 100.)
        };
        self.paint_color(next, w, cx)
    }
    fn palette(&self, p: &Picker, cx: &mut Context<Self>) -> (f32, Div) {
        let c = &p.value;
        let mut panel = div().rounded(px(14.));
        for hue in [false, true] {
            let bounds = Rc::new(Cell::default());
            let drag = bounds.clone();
            let mut area = div()
                .absolute()
                .left(px(15.))
                .top(px(if hue { 225. } else { 15. }))
                .w(px(230.))
                .h(px(if hue { 14. } else { 196. }))
                .rounded(px(7.))
                .cursor_pointer();
            if hue {
                for i in 0..6 {
                    let h = i as f32 * 60.;
                    area = area.child(
                        div()
                            .absolute()
                            .left(px(i as f32 * 230. / 6.))
                            .w(px(39.))
                            .h_full()
                            .bg(grad(
                                90.,
                                hsv(h, 100., 100.).color,
                                hsv(h + 60., 100., 100.).color,
                            )),
                    )
                }
            } else {
                area = area
                    .bg(grad(90., gpui::rgb(0xffffff), hsv(c.hue, 100., 100.).color))
                    .child(div().absolute().inset_0().rounded(px(7.)).bg(grad(
                        180.,
                        rgba(0),
                        gpui::rgb(0),
                    )))
            }
            let (x, y, color) = if hue {
                (c.hue / 360. * 230., 7., hsv(c.hue, 100., 100.).color)
            } else {
                (c.saturation * 2.3, (100. - c.brightness) * 1.96, c.color)
            };
            panel = panel.child(
                area.child(
                    div()
                        .absolute()
                        .left(px(x - 9.))
                        .top(px(y - 9.))
                        .size(px(18.))
                        .rounded_full()
                        .border_2()
                        .border_color(gpui::rgb(0xffffff))
                        .bg(color),
                )
                .child(track(&bounds))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                        w.focus(&v.focus);
                        v.sample(hue, e.position, bounds.get(), w, cx)
                    }),
                )
                .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, w, cx| {
                    if e.dragging() && drag.get().contains(&e.position) {
                        v.sample(hue, e.position, drag.get(), w, cx)
                    }
                })),
            )
        }
        panel = panel
            .child(
                row()
                    .absolute()
                    .left(px(263.))
                    .top(px(15.))
                    .w(px(220.))
                    .gap_2()
                    .child(div().size(px(26.)).rounded(px(5.)).bg(c.color))
                    .child(div().flex_1().truncate().child(p.label.clone()))
                    .child(self.btn("close-color", "x", "", cx, |v, w, cx| v.close_popup(w, cx))),
            )
            .child(
                div()
                    .absolute()
                    .top(px(49.))
                    .left(px(263.))
                    .text_size(px(11.))
                    .child("HEX"),
            );
        for (i, f) in p.fields.iter().enumerate() {
            let (x, y, width) = if i == 0 {
                (263., 75., 220.)
            } else {
                (
                    263. + ((i - 1) % 3) as f32 * 75.,
                    119. + ((i - 1) / 3) as f32 * 38.,
                    69.,
                )
            };
            panel = panel.child(
                row()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width))
                    .h(px(32.))
                    .rounded(px(7.))
                    .bg(self.c("input"))
                    .border_1()
                    .border_color(self.c("control-border"))
                    .pl(px(6.))
                    .text_size(px(11.))
                    .child(if i == 0 { "#" } else { CHANNELS[i] })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(f).appearance(false).bordered(false).small()),
                    ),
            )
        }
        let defaults = preferences::defaults();
        let saved = self.options.value["savedColors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .filter(|v| preferences::valid_color(v))
            .take(14)
            .collect::<Vec<_>>();
        let presets = highlight::KINDS
            .iter()
            .filter_map(|k| defaults["highlightColors"][k].as_str())
            .chain(["#8c929b"]);
        for (i, hex) in presets.chain(saved.iter().copied()).enumerate() {
            let Some(swatch) = parse(hex) else { continue };
            panel = panel.child(
                div()
                    .absolute()
                    .id(("swatch", i))
                    .left(px(263. + (i % 7) as f32 * 32.))
                    .top(px(if i < 7 {
                        201.
                    } else {
                        239. + ((i - 7) / 7) as f32 * 32.
                    }))
                    .size(px(26.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .bg(swatch.color)
                    .on_click(cx.listener(move |v, _: &ClickEvent, w, cx| {
                        v.paint_color(swatch.clone(), w, cx)
                    })),
            )
        }
        let i = saved.len();
        let remove = saved.contains(&c.hex.as_str());
        if remove || i < 14 {
            let hex = c.hex.clone();
            panel = panel.child(
                self.btn(
                    "save-color",
                    if remove { "trash" } else { "plus" },
                    "",
                    cx,
                    move |v, _, _| {
                        let Some(saved) = v.options.value["savedColors"].as_array_mut() else {
                            return;
                        };
                        saved.retain(|e| e != &hex);
                        if !remove && saved.len() < 14 {
                            saved.push(hex.clone().into())
                        }
                        v.save()
                    },
                )
                .absolute()
                .left(px(if remove {
                    433.
                } else {
                    263. + (i % 7) as f32 * 32.
                }))
                .top(px(if remove {
                    14.
                } else {
                    239. + (i / 7) as f32 * 32.
                })),
            )
        }
        (if i > 6 { 324. } else { 292. }, panel)
    }
}
