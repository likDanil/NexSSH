use super::*;
use nexssh_extensions::{Block, Placement, Slot};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Bus {
    pub(crate) painters: BTreeMap<String, nexssh_extensions::paint::PaintEntry>,
    pub(crate) canvas_focus: Option<(String, String, FocusHandle)>,
    pub(crate) mounts: BTreeMap<String, Vec<Block>>,
    started: BTreeSet<String>,
    pub(crate) interactions: VecDeque<(String, String, String)>,
    pending: VecDeque<(String, &'static str)>,
    tabs: (usize, Option<SessionId>),
    session: Option<(SessionId, SessionStatus)>,
    layout: (bool, bool, bool, u32, u32, u32, bool, bool),
    pub(crate) home: bool,
    pub(crate) empty_tabs: bool,
    data: u64,
    pub(crate) terminal: bool,
    pub(crate) page: Option<usize>,
    pub(crate) focused: bool,
    dialog: Option<String>,
    last_view: (bool, Option<usize>, bool, u64),
    hidden: std::cell::Cell<u8>,
    pub(crate) suspended: bool,
}

impl Bus {
    fn visible(&self, children: &[Block]) -> bool {
        match children {
            [Block::Ui(tree)] => {
                (!tree.terminal_only || self.terminal)
                    && tree.page.is_none_or(|p| self.page == Some(p))
                    && (!tree.home_only || self.home)
                    && (!tree.no_tabs || self.empty_tabs)
            }
            _ => true,
        }
    }

    pub(crate) fn tree(&self, slot: Slot) -> Option<(&str, &nexssh_extensions::Ui)> {
        if self.suspended {
            return None;
        }
        for (owner, mounts) in self.mounts.iter().rev() {
            for b in mounts.iter().rev() {
                if let Block::Mount(target, Placement::Replace, children) = b
                    && *target == slot
                    && self.visible(children)
                {
                    return match children.as_slice() {
                        [Block::Ui(tree)] => Some((owner, tree.as_ref())),
                        _ => None,
                    };
                }
            }
        }
        None
    }

    #[cfg(debug_assertions)]
    pub fn has_mounts(&self, id: &str) -> bool {
        self.mounts.contains_key(id)
    }
    pub fn apply(&mut self, id: String, mounts: Vec<Block>) {
        if mounts.is_empty() {
            self.mounts.remove(&id);
        } else {
            self.mounts.insert(id, mounts);
        }
    }
    pub fn reconcile(&mut self, registry: &nexssh_extensions::Registry) {
        self.painters.retain(|id, _| registry.enabled(id));
        if self
            .canvas_focus
            .as_ref()
            .is_some_and(|(id, _, _)| !registry.enabled(id))
        {
            self.canvas_focus = None;
        }
        self.interactions.retain(|(id, _, _)| registry.enabled(id));
        self.started.retain(|id| registry.enabled(id));
        self.pending.retain(|(id, _)| registry.enabled(id));
        self.mounts.retain(|id, _| registry.enabled(id));
    }
    pub fn replaces(&self, slot: Slot) -> bool {
        !self.suspended
            && self.mounts.values().flatten().any(
                |b| matches!(b,Block::Mount(s,Placement::Replace,c) if *s==slot && self.visible(c)),
            )
    }
    pub fn hidden_terminal(&self) -> bool {
        !self.suspended && self.terminal && self.hidden.get() != 0
    }
}

impl Client {
    pub(crate) fn tick_extensions(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.extension_bus.suspended {
            return;
        }
        let session = self.current().map(|t| (t.id, t.status));
        let data = if self
            .extensions
            .items()
            .any(|m| m.events.contains("data") && self.extensions.enabled(&m.id))
        {
            self.ui_data_revision(cx)
        } else {
            0
        };
        let files = if self
            .extensions
            .items()
            .any(|m| m.events.contains("files") && self.extensions.enabled(&m.id))
        {
            self.ui_files_revision()
        } else {
            0
        };
        let dialog = self.public_dialog_name();
        let bus = &mut self.extension_bus;

        let tabs = (self.tabs.len(), self.active);
        let layout = (
            self.sidebar,
            self.compact,
            self.show_status,
            self.font.to_bits(),
            self.viewport_width.to_bits(),
            self.viewport_height.to_bits(),
            self.theme == 0,
            self.english,
        );
        let changes = [
            ("tabs", bus.tabs != tabs),
            ("session", bus.session != session),
            ("layout", bus.layout != layout),
            ("dialog", bus.dialog != dialog),
            ("data", bus.data != data),
            ("terminal", bus.last_view.0 != bus.terminal),
            ("settings", bus.last_view.1 != bus.page),
            ("focus", bus.last_view.2 != bus.focused),
            ("files", bus.last_view.3 != files),
        ];
        bus.last_view = (bus.terminal, bus.page, bus.focused, files);
        bus.data = data;
        bus.tabs = tabs;
        bus.layout = layout;
        bus.dialog = dialog;
        bus.session = session;
        for m in self
            .extensions
            .items()
            .filter(|m| !m.events.is_empty() && self.extensions.enabled(&m.id))
        {
            let first = !bus.started.contains(&m.id);
            if first {
                bus.started.insert(m.id.clone());
            }
            for (event, changed) in std::iter::once(("startup", first)).chain(changes) {
                if changed
                    && m.events.contains(event)
                    && !bus
                        .pending
                        .iter()
                        .any(|(id, key)| *id == m.id && *key == event)
                {
                    bus.pending.push_back((m.id.clone(), event));
                }
            }
        }
        if !self.extension_busy
            && let Some((id, key, input)) = bus.interactions.pop_front()
        {
            self.dispatch_extension(&id, &key, input, w, cx);
            return;
        }
        if !self.extension_busy
            && let Some((id, key)) = bus.pending.pop_front()
        {
            self.dispatch_extension(&id, &format!("app:{key}"), String::new(), w, cx);
        }
    }

    pub(crate) fn extension_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &e.keystroke;
        let mods = k.modifiers;
        if mods.control && mods.alt && mods.shift {
            if matches!(k.key.as_str(), "escape" | "f12") {
                self.extension_bus.suspended = !self.extension_bus.suspended;
                self.publish_profiles();
                self.extension_bus.interactions.clear();
                if matches!(
                    self.modal.as_ref().map(|m| &m.kind),
                    Some(dialogs::Kind::Extension(..))
                ) {
                    self.dismiss(w, cx);
                }
                self.extension_panel = None;
                w.focus(&self.focus);
                cx.notify();
                return true;
            }
            if self.modal.is_none() && !self.extension_bus.suspended {
                let shortcut = format!("ctrl-alt-shift-{}", k.key.to_ascii_lowercase());
                let target = self
                    .extensions
                    .items()
                    .find(|m| {
                        self.extensions.enabled(&m.id) && m.shortcut.as_ref() == Some(&shortcut)
                    })
                    .map(|m| (m.id.clone(), m.events.contains("shortcut")));
                if let Some((id, notify)) = target {
                    if notify {
                        self.dispatch_extension(&id, "app:shortcut", shortcut, w, cx);
                    } else {
                        self.open_extension(&id, w, cx);
                    }
                    cx.notify();
                    return true;
                }
            }
        }
        if self.modal.is_some() {
            return false;
        }
        if self.extension_bus.hidden_terminal() && self.focus.is_focused(w) {
            if k.key == "escape" {
                self.extension_bus.suspended = true;
                self.publish_profiles();
                cx.notify();
            }
            if mods.control && k.key == "," {
                self.dialog(dialogs::Kind::Settings, w, cx);
            }
            return true;
        }
        false
    }

    pub(crate) fn compose_extensions(
        &self,
        slot: Slot,
        original: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let bit = match slot {
            Slot::Body => 1,
            Slot::Pane => 2,
            Slot::Terminal => 4,
            _ => 0,
        };
        let hidden = &self.extension_bus.hidden;
        hidden.set(hidden.get() & !bit);
        if self.extension_bus.suspended || self.extension_bus.mounts.is_empty() {
            return original;
        }
        let mut original = Some(original);
        let winner = self
            .extension_bus
            .mounts
            .iter()
            .rev()
            .find_map(|(id, blocks)| {
                blocks.iter().enumerate().rev().find_map(|(i, b)| match b {
                    Block::Mount(s, Placement::Replace, c)
                        if *s == slot && self.extension_bus.visible(c) =>
                    {
                        Some((id, i))
                    }
                    _ => None,
                })
            });
        let mut before = vec![];
        let mut after = vec![];
        let mut replacement = None;
        for (owner, mounts) in &self.extension_bus.mounts {
            for (i, b) in mounts.iter().enumerate() {
                let Block::Mount(target, placement, children) = b else {
                    continue;
                };
                if *target != slot
                    || (*placement == Placement::Replace && winner != Some((owner, i)))
                {
                    continue;
                }
                if !self.extension_bus.visible(children) {
                    continue;
                }
                let scope = format!("slot-{slot:?}-{i}");
                if let [Block::Ui(tree)] = children.as_slice() {
                    let view = if *placement == Placement::Replace {
                        self.tree_with_original(owner, &scope, tree, &mut original, cx)
                    } else {
                        self.render_tree(owner, &scope, tree, cx)
                    };
                    match placement {
                        Placement::Before => before.push(view),
                        Placement::After => after.push(view),
                        Placement::Replace => replacement = Some(view),
                    }
                    continue;
                }
                let mut index = 0;
                let mut group = div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_shrink_0()
                    .gap_1()
                    .px_2()
                    .bg(self.c("surface"));
                for child in children {
                    group = group.child(self.extension_block(owner, &scope, child, &mut index, cx));
                }
                match placement {
                    Placement::Before => before.push(group),
                    Placement::After => after.push(group),
                    Placement::Replace => replacement = Some(group),
                }
            }
        }
        if before.is_empty() && after.is_empty() && replacement.is_none() {
            return original.unwrap();
        }
        if replacement.is_some() && original.is_some() {
            hidden.set(hidden.get() | bit);
        }
        let mut wrapper = div()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_hidden();
        wrapper = match slot {
            Slot::Files => wrapper
                .w(px(self.files_width.min(
                    (self.viewport_width
                        - if self.sidebar { self.sidebar_width } else { 0. }
                        - 192.)
                        .max(260.),
                )))
                .h_full()
                .flex_shrink_0(),
            Slot::SettingsNav => wrapper
                .w(px(if self.viewport_width < 890. {
                    200.
                } else {
                    246.
                }))
                .h_full()
                .flex_shrink_0(),
            Slot::Title | Slot::Status | Slot::Commands => wrapper.flex_shrink_0(),
            Slot::Sidebar => wrapper.w(px(self.sidebar_width)).h_full().flex_shrink_0(),
            _ => wrapper.flex_1().h_full(),
        };
        if slot == Slot::Title && self.extension_bus.tree(slot).is_some() && original.is_some() {
            if let Some(title) = replacement.take() {
                replacement = Some(
                    layout::row()
                        .child(title.flex_1())
                        .child(self.window_drag().flex_none().w(px(20.)))
                        .child(self.window_buttons(cx)),
                );
            }
        } else if replacement.is_some()
            && original.is_some()
            && matches!(slot, Slot::Title | Slot::Body)
        {
            wrapper = wrapper.child(
                layout::row()
                    .h(px(36.))
                    .flex_shrink_0()
                    .child(self.btn(
                        "restore-extension-ui",
                        "sidebar",
                        self.tr("Вернуть интерфейс", "Restore UI"),
                        cx,
                        |v, w, _| {
                            v.extension_bus.suspended = true;
                            v.publish_profiles();
                            w.focus(&v.focus)
                        },
                    ))
                    .child(self.window_drag())
                    .child(self.window_buttons(cx)),
            );
        }
        wrapper
            .children(before)
            .children(replacement.or(original))
            .children(after)
    }
}

#[cfg(test)]
mod tests {
    use super::Bus;
    use nexssh_extensions::{Slot, Ui};
    #[test]
    fn page_specific_mount_falls_back_when_inactive() {
        let mut bus = Bus::default();
        bus.apply("base".into(), vec![Ui::default().mount(Slot::SettingsPage)]);
        bus.apply(
            "page".into(),
            vec![
                Ui {
                    page: Some(2),
                    ..Ui::default()
                }
                .mount(Slot::SettingsPage),
            ],
        );
        assert_eq!(bus.tree(Slot::SettingsPage).unwrap().0, "base");
        bus.page = Some(2);
        assert_eq!(bus.tree(Slot::SettingsPage).unwrap().0, "page");
        bus.suspended = true;
        assert!(bus.tree(Slot::SettingsPage).is_none());
    }
}
