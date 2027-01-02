//! Dialog templates are resolved in the host. Native field values never cross the ABI.
use super::*;
use nexssh_extensions::{Block, Placement, Slot, Ui};
use serde_json::{Value, json};

impl Modal {
    fn template_key(&self, center: bool) -> Option<&str> {
        use Kind::*;
        Some(match &self.kind {
            Extension(_, key, _) => key,
            Edit(s) if s.id.is_empty() => "add",
            Edit(_) => "edit",
            Quick => "quick",
            Search => "search",
            History => "history",
            Tabs => "tabs",
            ServerTabs(_) => "server_tabs",
            TabOptions(_) => "tab_options",
            Session => "session",
            NewTab => "new_tab",
            Shell => "shell",
            FileMenu(_) => "file_menu",
            Group(_) => "group",
            CloneGroup(..) => "clone_group",
            Ungroup(_) => "ungroup",
            Forward => "forward",
            Folder => "folder",
            Mode(_) => "mode",
            Upload => "upload",
            Download(_) => "download",
            Rename(_) => "rename",
            Remove(_) => "remove",
            Delete(_) => "delete",
            Log => "log",
            Settings => "settings",
            Quit => "quit",
            WhatsNew(_) => "whats_new",
            RestoreTabs => "restore_tabs",
            Activity if center => "notifications",
            S3(s3::Page::Form) => "s3",
            S3(s3::Page::Folder) => "s3_folder",
            S3(s3::Page::Preview(_)) => "s3_preview",
            S3(s3::Page::Delete(_)) => "s3_delete",
            S3(s3::Page::Forget) => "s3_forget",
            // Decisions involving credentials, trust, permissions or code execution stay native.
            Activity | Auth(..) | Permission(_) | InstallUpdate | RemoteEdit(_) | Paste(..)
            | RenewToken | RemoveTunnel | ForgetTunnel | Backup | Load | Restore(_) => return None,
        })
    }
}
impl Client {
    pub(crate) fn public_dialog_name(&self) -> Option<String> {
        let m = self.modal.as_ref()?;
        if matches!(m.kind, Kind::Extension(..)) {
            return None;
        }
        m.template_key(self.notification_center())
            .map(str::to_owned)
    }
    pub(super) fn protected_frame(&self, m: &Modal) -> Option<&Ui> {
        if m.template_key(self.notification_center()).is_some() {
            return None;
        }
        self.find_dialog("protected", None)
            .and_then(|(_, n)| (n.dialog == "protected").then_some(n))
    }
    fn find_dialog(&self, key: &str, custom: Option<&str>) -> Option<(&str, &Ui)> {
        if self.extension_bus.suspended {
            return None;
        }
        for pattern in [key, "*"] {
            if custom.is_some() && pattern == "*" {
                break;
            }
            for (id, mounts) in self.extension_bus.mounts.iter().rev() {
                if custom.is_some_and(|s| s != id) || !self.extensions.enabled(id) {
                    continue;
                }
                for block in mounts.iter().rev() {
                    if let Block::Mount(Slot::Dialog, Placement::Replace, children) = block
                        && let [Block::Ui(tree)] = children.as_slice()
                        && tree.dialog == pattern
                        && self.viewport_width >= tree.min_width as f32
                        && (tree.max_width == 0 || self.viewport_width <= tree.max_width as f32)
                    {
                        return Some((id, tree));
                    }
                }
            }
        }
        None
    }
    fn dialog_template(&self, m: &Modal) -> Option<(&str, &Ui)> {
        if m.native_view {
            return None;
        }
        let owner = if let Kind::Extension(owner, _, _) = &m.kind {
            Some(owner.as_str())
        } else {
            None
        };
        self.find_dialog(m.template_key(self.notification_center())?, owner)
    }
    pub(crate) fn extension_notice(&self, cx: &mut Context<Self>) -> Div {
        let d = div().truncate().child(self.notice.clone());
        if let Some((id, n)) = self.extension_bus.tree(Slot::Notice) {
            self.tree_with_original(id, "extension-notice", n, &mut Some(d), cx)
        } else {
            d
        }
    }
    pub(crate) fn add_dialog_vars(&self, v: &mut Value) {
        if let Some(m) = &self.modal {
            v["dialog_title"] = m.title.clone().into();
            v["dialog_error"] = m.error.clone().into();
            v["has_error"] = (!m.error.is_empty()).into();
            v["dialog_submit"] = m.button().into();
            v["dialog_kind"] = m.template_key(self.notification_center()).into();
            v["has_fields"] = (!m.fields.is_empty()).into();
        }
    }
    pub(crate) fn dialog_fields(&self) -> Vec<Value> {
        self.modal
            .as_ref()
            .map(|m| {
                m.fields.iter().enumerate().map(|(i,(label,_))|
            json!({"id":i.to_string(),"label":label,"secret":m.secrets.contains_key(&i)})).collect()
            })
            .unwrap_or_default()
    }
    pub(crate) fn extension_field(
        &self,
        owner: &str,
        widget: &str,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(m) = &self.modal else { return div() };
        if widget == "dialog_body" {
            return div().child(m.body.clone());
        }
        if let Kind::Extension(id, _, fields) = &m.kind {
            if owner != id {
                return div();
            }
            let Some(i) = fields.iter().position(|(name, _, _)| name == key) else {
                return div();
            };
            let f = &m.fields[i].1;
            if fields[i].2 && widget == "form_toggle" {
                let active = f.read(cx).value().as_str() == "true";
                let f = f.clone();
                return div().child(
                    row()
                        .id(SharedString::from(format!("ext-toggle-{key}")))
                        .cursor_pointer()
                        .w(px(40.))
                        .h(px(23.))
                        .rounded_full()
                        .px(px(3.))
                        .bg(if active { rgb(0x389d80) } else { rgb(0x63666e) })
                        .when(active, |d| d.justify_end())
                        .child(div().size(px(17.)).bg(rgb(0xffffff)).rounded_full())
                        .on_click(cx.listener(move |v, _, w, cx| {
                            if v.modal.as_ref().is_some_and(|m| {
                                matches!(m.kind, Kind::Extension(..))
                                    && m.fields.get(i).is_some_and(|x| x.1 == f)
                            }) {
                                f.update(cx, |s, cx| {
                                    s.set_value(if active { "false" } else { "true" }, w, cx)
                                });
                                cx.notify();
                            }
                        })),
                );
            }
            if !fields[i].2 && widget == "form_input" {
                return div().child(Input::new(f));
            }
        } else if widget == "dialog_field"
            && let Ok(i) = key.parse::<usize>()
            && let Some((label, f)) = m.fields.get(i)
        {
            if m.secrets.contains_key(&i) {
                return self.secret_field(m, i, label, false, cx);
            }
            return div().child(Input::new(f).disabled(matches!(m.kind, Kind::Log)));
        }
        div()
    }
    pub(crate) fn open_extension_form(
        &mut self,
        owner: &str,
        name: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = format!("custom:{name}");
        let Some((_, tree)) = self.find_dialog(&key, Some(owner)) else {
            return;
        };
        let mut fields = Vec::new();
        visit(tree, &mut |n| {
            if matches!(n.widget.as_str(), "form_input" | "form_toggle") {
                fields.push((
                    n.field.clone(),
                    n.initial.clone(),
                    n.widget == "form_toggle",
                ));
            }
        });
        self.dialog(Kind::Extension(owner.to_owned(), key, fields), w, cx);
    }
    pub(super) fn submit_extension_form(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.modal.as_ref() else {
            return false;
        };
        let Kind::Extension(owner, key, fields) = &m.kind else {
            return false;
        };
        let Some((_, tree)) = self.dialog_template(m) else {
            self.dismiss(w, cx);
            return true;
        };
        let mut values = json!({});
        for ((name, _, toggle), (_, f)) in fields.iter().zip(&m.fields) {
            let text = f.read(cx).value();
            values[name] = if *toggle {
                (text.as_str() == "true").into()
            } else {
                text.to_string().into()
            };
        }
        let mut missing = false;
        visit(tree, &mut |n| {
            if n.required && matches!(n.widget.as_str(), "form_input" | "form_toggle") {
                let v = &values[&n.field];
                missing |= !v
                    .as_bool()
                    .unwrap_or_else(|| v.as_str().is_some_and(|s| !s.trim().is_empty()));
            }
        });
        let input = values.to_string();
        let error = if missing {
            Some(self.tr("Заполните обязательные поля", "Complete required fields"))
        } else if input.len() > 4096 {
            Some(self.tr("Слишком много данных", "Form exceeds 4096 bytes"))
        } else if self.extension_busy && self.extension_bus.interactions.len() >= 32 {
            Some(self.tr("Повторите через секунду", "Try again shortly"))
        } else {
            None
        };
        if let Some(error) = error {
            self.modal.as_mut().unwrap().error = error.to_owned();
            cx.notify();
            return true;
        }
        let owner = owner.clone();
        let event = format!("dialog:{}:submit", &key["custom:".len()..]);
        self.dismiss(w, cx);
        self.dispatch_extension(&owner, &event, input, w, cx);
        true
    }
    pub(crate) fn extension_dialog_action(
        &mut self,
        owner: &str,
        action: &str,
        id: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(m) = &self.modal else { return };
        if !self.dialog_template(m).is_some_and(|(o, _)| o == owner) {
            return;
        }
        match action {
            "dialog_cancel" => self.dismiss(w, cx),
            "dialog_submit"
                if matches!(
                    m.kind,
                    Kind::Quick
                        | Kind::Extension(..)
                        | Kind::Edit(_)
                        | Kind::Search
                        | Kind::Forward
                        | Kind::History
                        | Kind::Folder
                        | Kind::Mode(_)
                        | Kind::Upload
                        | Kind::Download(_)
                        | Kind::Rename(_)
                        | Kind::Group(_)
                        | Kind::CloneGroup(..)
                        | Kind::S3(s3::Page::Form | s3::Page::Folder)
                ) =>
            {
                self.submit(w, cx)
            }
            "dialog_submit" => self.modal.as_mut().unwrap().native_view = true,
            "dialog_native" if !matches!(m.kind, Kind::Extension(..)) => {
                self.modal.as_mut().unwrap().native_view = true
            }
            "notification_choose" => self.notification_choose(id, w, cx),
            "dialog_action"
                if matches!(
                    m.kind,
                    Kind::Tabs | Kind::ServerTabs(_) | Kind::Extension(..)
                ) && id.starts_with("select:") =>
            {
                let tab = &id[7..];
                self.dismiss(w, cx);
                if self.modal.is_none() {
                    self.ui_click(owner, "select", tab, w, cx);
                }
            }
            "dialog_action" => {
                let target = match &m.kind {
                    Kind::FileMenu(path)
                        if matches!(
                            id,
                            "file_open"
                                | "file_edit"
                                | "file_download"
                                | "file_rename"
                                | "file_mode"
                                | "file_remove"
                        ) =>
                    {
                        path.clone()
                    }
                    Kind::TabOptions(tab) if matches!(id, "close_tab" | "reconnect" | "select") => {
                        tab.to_string()
                    }
                    Kind::Shell
                    | Kind::NewTab
                    | Kind::Session
                    | Kind::Tabs
                    | Kind::ServerTabs(_)
                    | Kind::Extension(..)
                        if matches!(
                            id,
                            "quick"
                                | "local"
                                | "add"
                                | "add_s3"
                                | "history"
                                | "settings"
                                | "tabs"
                                | "find"
                                | "forward"
                                | "toggle_files"
                                | "home"
                                | "activity"
                                | "shell"
                        ) =>
                    {
                        String::new()
                    }
                    _ => return,
                };
                self.dismiss(w, cx);
                if self.modal.is_none() {
                    self.ui_click(owner, id, &target, w, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }
    pub(crate) fn extension_overlay(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        let Some((owner, n)) = self.dialog_template(m) else {
            if matches!(m.kind, Kind::Extension(..)) {
                return self.backdrop(cx).child(
                    self.panel(320.)
                        .p_4()
                        .child(self.tr("Форма недоступна · Esc", "Form unavailable · Esc")),
                );
            }
            return self.overlay(m, cx);
        };
        let mut original = n.contains_widget("original").then(|| self.overlay(m, cx));
        let content = self.tree_with_original(owner, "extension-dialog", n, &mut original, cx);
        let mut root = div().absolute().inset_0().occlude().flex();
        if n.position == "screen" || n.contains_widget("original") {
            return root.child(div().size_full().child(content));
        }
        let width = (if n.width == 0 { 460. } else { n.width as f32 })
            .min((self.viewport_width - 16.).max(1.));
        let height = (if n.height == 0 { 350. } else { n.height as f32 })
            .min((self.viewport_height - 16.).max(1.));
        root = root
            .bg(rgba(0x06081199))
            .child(div().absolute().inset_0().on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, w, cx| v.dismiss(w, cx)),
            ));
        let mut panel = div()
            .occlude()
            .flex()
            .flex_col()
            .w(px(width))
            .max_h(relative(0.96))
            .min_h_0()
            .shadow_lg();
        match n.position.as_str() {
            "top" => root = root.justify_center().items_start().pt(px(12.)),
            "bottom" => root = root.justify_center().items_end().pb(px(12.)),
            "left" => root = root.justify_start().items_center().pl(px(12.)),
            "right" => root = root.justify_end().items_center().pr(px(12.)),
            "anchor" | "absolute" => {
                let (x, y) = m
                    .anchor
                    .filter(|_| n.position == "anchor")
                    .map(|p| (f32::from(p.x), f32::from(p.y)))
                    .unwrap_or((n.x as f32, n.y as f32));
                panel = panel
                    .absolute()
                    .left(px(x.clamp(8., (self.viewport_width - width - 8.).max(8.))))
                    .top(px(y.clamp(8., (self.viewport_height - height - 8.).max(8.))));
            }
            _ => root = root.justify_center().items_center(),
        }
        root.child(panel.child(content))
    }
}
fn visit(n: &Ui, f: &mut impl FnMut(&Ui)) {
    f(n);
    for child in &n.children {
        visit(child, f);
    }
}
