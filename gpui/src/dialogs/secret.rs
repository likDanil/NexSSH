//! Short-lived state for masked inputs. No secret text or key history is retained here.
use super::*;
use gpui_component::{Sizable, tooltip::Tooltip};
use nexssh_core::secrets::Secrets;

#[derive(Default)]
pub(super) struct Entry {
    started: bool,
    changed: bool,
}

impl Entry {
    pub(super) fn edited(&mut self, empty: bool, by_user: bool) {
        if empty {
            *self = Self::default();
        } else if by_user {
            self.started = true;
        }
    }

    fn keyboard_changed(&mut self) {
        self.changed |= self.started;
    }
}

impl Modal {
    pub(crate) fn keyboard_changed(&mut self) {
        if let Some(entry) = self.focused.and_then(|i| self.secrets.get_mut(&i)) {
            entry.keyboard_changed();
        }
    }
}

enum Saved {
    Password(String),
    Tunnel(String),
}

impl Client {
    pub(crate) fn hide_secret(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.held_secret.take() {
            field.update(cx, |f, cx| f.set_masked(true, w, cx));
            cx.notify();
        }
    }

    fn show_secret(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.hide_secret(w, cx);
        let Some(m) = self.modal.as_ref() else { return };
        if !w.is_window_active() || !m.secrets.contains_key(&i) {
            return;
        }
        let field = m.fields[i].1.clone();
        let source = match &m.kind {
            Kind::Edit(s) if (12..=13).contains(&i) => {
                if m.forget[i - 12] {
                    return;
                }
                m.has_secret[i - 12].then(|| {
                    Saved::Password(if i == 12 {
                        Secrets::password_account(&s.id)
                    } else {
                        Secrets::jump_password_account(&s.id)
                    })
                })
            }
            Kind::Settings
                if i == 14
                    && !self.integration.state.id.is_empty()
                    && m.fields[13].1.read(cx).value().as_str() == self.integration.state.id =>
            {
                Some(Saved::Tunnel(self.integration.state.id.clone()))
            }
            _ => None,
        };
        self.held_secret = Some(field.clone());
        field.update(cx, |f, cx| f.set_masked(false, w, cx));
        cx.notify();
        let Some(source) = source.filter(|_| field.read(cx).text().len() == 0) else {
            return;
        };
        let core = self.core.clone();
        let task = self.runtime.spawn_blocking(move || {
            let result = match &source {
                Saved::Password(account) => core.secrets.get(account).map_err(|e| e.to_string()),
                Saved::Tunnel(id) => secure_tunnel::saved_key(&core, id).map_err(|e| e.to_string()),
            };
            (source, result)
        });
        cx.spawn_in(w, async move |view, cx| {
            if let Ok((source, result)) = task.await {
                let _ = view.update_in(cx, |v, w, cx| {
                    // Releasing the button, changing credentials or switching dialogs
                    // while the vault is opening must never reveal or overwrite a field.
                    if !w.is_window_active()
                        || v.held_secret.as_ref() != Some(&field)
                        || field.read(cx).text().len() != 0
                    {
                        return;
                    }
                    let Some(m) = v
                        .modal
                        .as_mut()
                        .filter(|m| m.fields.get(i).is_some_and(|f| f.1 == field))
                    else {
                        return;
                    };
                    match source {
                        Saved::Tunnel(id)
                            if v.integration.state.id != id
                                || m.fields[13].1.read(cx).value().as_str() != id =>
                        {
                            return;
                        }
                        Saved::Password(_) if m.forget[i - 12] => return,
                        _ => {}
                    }
                    match result {
                        Ok(Some(secret)) => {
                            field.update(cx, |f, cx| f.set_value(secret.to_string(), w, cx))
                        }
                        Err(e) => m.error = e,
                        _ => {}
                    }
                    cx.notify()
                });
            }
        })
        .detach();
    }

    fn secret_eye(&self, m: &Modal, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let visible = self.held_secret.as_ref() == Some(&m.fields[i].1);
        let tip = self.tr("Удерживайте, чтобы показать", "Hold to reveal");
        let hover = self.c("hover");
        row()
            .id(("password-eye", i))
            .w(px(28.))
            .h(px(30.))
            .flex_shrink_0()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .when(visible, |d| d.bg(self.c("active")))
            .child(icon(if visible { "eyeOff" } else { "eye" }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    v.show_secret(i, w, cx)
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, w, cx| v.hide_secret(w, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _, w, cx| v.hide_secret(w, cx)),
            )
            .on_hover(cx.listener(move |v, hover: &bool, w, cx| {
                if !*hover && visible {
                    v.hide_secret(w, cx)
                }
            }))
            .when(!visible, |d| {
                d.tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
            })
    }

    fn secret_input(&self, m: &Modal, i: usize, disabled: bool, cx: &mut Context<Self>) -> Div {
        let mut line = row().w_full().gap_1().child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(&m.fields[i].1).small().disabled(disabled)),
        );
        if !disabled || matches!(m.kind, Kind::Settings) {
            line = line.child(self.secret_eye(m, i, cx));
        }
        div().w_full().flex().flex_col().gap_1().child(line).when(
            !disabled
                && self.options.boolean("keyboardIndicators.warning")
                && m.secrets.get(&i).is_some_and(|e| e.changed),
            |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(self.c("amber"))
                        .child(self.tr(
                            "Раскладка или Caps Lock изменились. Проверьте пароль.",
                            "Layout or Caps Lock changed. Check your password.",
                        )),
                )
            },
        )
    }

    pub(super) fn secret_control(
        &self,
        m: &Modal,
        i: usize,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .when_some(self.keyboard_badge(keyboard::Place::Field), |d, b| {
                d.child(row().justify_end().child(b))
            })
            .child(self.secret_input(m, i, disabled, cx))
    }

    pub(super) fn secret_field(
        &self,
        m: &Modal,
        i: usize,
        label: &str,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_1()
            .child(
                row()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(self.c("text-2"))
                            .child(label.to_owned()),
                    )
                    .when_some(self.keyboard_badge(keyboard::Place::Field), |d, b| {
                        d.child(b)
                    }),
            )
            .child(self.secret_input(m, i, disabled, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::Entry;
    #[test]
    fn change_warning_is_sticky_only_for_a_user_edit() {
        let mut e = Entry::default();
        e.edited(false, false);
        e.keyboard_changed();
        assert!(!e.changed);
        e.edited(false, true);
        assert!(!e.changed);
        e.keyboard_changed();
        e.keyboard_changed();
        e.edited(false, true);
        assert!(e.changed);
        e.edited(true, true);
        e.keyboard_changed();
        assert!(!e.changed);
    }
}
