use super::*;
use nexssh_core::edit::{EditId, EditInfo, EditState, Refusal, Resolution};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Open,
    Save(EditId),
    ReloadSudo(EditId),
    Resolve(EditId, Resolution),
    Stop(EditId),
}

impl Action {
    fn accepts(self, state: EditState) -> bool {
        match self {
            Self::Save(_) => state == EditState::Denied,
            Self::ReloadSudo(_) | Self::Resolve(..) => state == EditState::Conflict,
            Self::Stop(_) => state != EditState::Uploading,
            Self::Open => false,
        }
    }

    fn label(self) -> &'static str {
        ui(match self {
            Self::Open => "edit.openWithSudo",
            Self::Save(_) => "edit.useSudo",
            Self::ReloadSudo(_) => "gpui.reloadSudo",
            Self::Resolve(_, Resolution::Reload) => "edit.takeTheirs",
            Self::Resolve(_, Resolution::Overwrite) => "edit.overwrite",
            Self::Stop(_) => "edit.stop",
        })
    }
}

/// A prompt identifies a specific file and SSH transport, independent of the selected tab.
/// It never carries a password through the UI queue.
#[derive(Clone)]
pub(crate) struct EditRequest {
    pub(crate) session: SessionId,
    instance: Option<u64>,
    server: String,
    path: String,
    action: Action,
    pub(crate) password: bool,
    wrong: bool,
}

impl EditRequest {
    pub(crate) fn label(&self) -> &'static str {
        self.action.label()
    }
    pub(crate) fn title(&self) -> &'static str {
        if self.password {
            return ui("edit.passwordTitle");
        }
        match self.action {
            Action::ReloadSudo(_) | Action::Resolve(_, Resolution::Reload) => {
                ui("gpui.replaceLocal")
            }
            Action::Resolve(_, Resolution::Overwrite) => ui("gpui.replaceRemote"),
            Action::Stop(_) => ui("gpui.stopEdit"),
            Action::Save(_) => ui("gpui.sudoSave"),
            Action::Open => self.label(),
        }
    }

    pub(crate) fn description(&self) -> String {
        let detail = match self.action {
            Action::Open => ui("edit.readDeniedMessage"),
            Action::Save(_) => ui("edit.deniedMessage"),
            Action::ReloadSudo(_) | Action::Resolve(_, Resolution::Reload) => {
                ui("gpui.reloadWarning")
            }
            Action::Resolve(_, Resolution::Overwrite) => ui("gpui.overwriteWarning"),
            Action::Stop(_) => ui("gpui.unsent"),
        };
        let mut text = format!(
            "{}\n{}\n\n{}",
            self.server,
            self.path,
            detail.replace("{path}", &self.path)
        );
        if self.password {
            text.push_str(&format!("\n{}", ui("gpui.editPassword")));
        }
        if self.wrong {
            text.push_str(&format!("\n{}", ui("edit.wrongPassword")));
        }
        text
    }

    fn valid(&self, client: &Client) -> bool {
        if !client.tabs.iter().any(|t| t.id == self.session) {
            return false;
        }
        if !matches!(self.action, Action::Stop(_))
            && (self.instance.is_none()
                || self.instance != client.core.sessions.ssh_instance(self.session))
        {
            return false;
        }
        let id = match self.action {
            Action::Open => return true,
            Action::Save(id)
            | Action::ReloadSudo(id)
            | Action::Stop(id)
            | Action::Resolve(id, _) => id,
        };
        client.edits.get(id).is_some_and(|e| {
            e.session_id == self.session
                && e.remote_path == self.path
                && self.action.accepts(e.state)
                && match self.action {
                    Action::ReloadSudo(_) => e.reload_requires_sudo,
                    Action::Resolve(_, Resolution::Reload) => !e.reload_requires_sudo,
                    _ => true,
                }
        })
    }
}

impl Client {
    fn file_request_for(&self, session: SessionId, path: String, action: Action) -> EditRequest {
        let server = self
            .tabs
            .iter()
            .find(|t| t.id == session)
            .map(|t| format!("{}{}", t.title, self.tab_label(Some(session))))
            .unwrap_or_default();
        EditRequest {
            session,
            path,
            action,
            server,
            instance: self.core.sessions.ssh_instance(session),
            password: false,
            wrong: false,
        }
    }

    pub(crate) fn next_edit_prompt(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        while let Some(req) = self.edit_prompts.pop_front() {
            if req.valid(self) {
                self.dialog(Kind::RemoteEdit(req), w, cx);
                break;
            }
        }
    }

    pub(crate) fn edit_remote(&mut self, path: String) {
        let Some(id) = self.active else { return };
        let req = self.file_request_for(id, path, Action::Open);
        self.start_editor(req, false, None);
    }

    fn start_editor(&self, mut req: EditRequest, sudo: bool, password: Option<String>) {
        let edits = self.edits.clone();
        let tx = self.tx.clone();
        let Some(instance) = req.instance else { return };
        self.runtime.spawn(async move {
            let result = if sudo {
                edits
                    .open_sudo_on(req.session, instance, &req.path, password)
                    .await
            } else {
                edits.open(req.session, &req.path).await
            };
            let message = match result {
                Ok(info) => Message::EditReady(req, info.id),
                Err(Refusal::Denied { .. }) if !sudo => Message::EditPrompt(req),
                Err(Refusal::Password { wrong, .. }) => {
                    req.password = true;
                    req.wrong = wrong;
                    Message::EditPrompt(req)
                }
                Err(Refusal::Denied { message } | Refusal::Failed { message }) => {
                    Message::Notice(message)
                }
            };
            let _ = tx.try_send(message);
        });
    }

    pub(crate) fn launch_file_editor(&mut self, req: EditRequest, id: EditId) {
        // An open may finish while the user is closing or reconnecting the tab.
        if !self.tabs.iter().any(|t| t.id == req.session) {
            self.edits.stop_session(req.session);
            return;
        }
        let Some(info) = self.edits.get(id) else {
            return;
        };
        if !req.valid(self) {
            self.notice = ui("gpui.editExpired").into();
            return;
        }
        let options = self.options.value.clone();
        let tx = self.tx.clone();
        self.runtime.spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                editor::launch(&options, std::path::Path::new(&info.local_path))
            })
            .await;
            let error = match result {
                Ok(Ok(_)) => return,
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            let _ = tx.try_send(Message::Notice(error));
        });
    }

    pub(crate) fn confirm_edit(
        &self,
        req: &EditRequest,
        password: Option<String>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(req.valid(self), ui("gpui.editExpired"));
        if req.password {
            let value = password.as_deref().unwrap_or_default();
            anyhow::ensure!(!value.is_empty(), ui("gpui.passwordRequired"));
            anyhow::ensure!(
                !value.contains(['\n', '\r', '\0']) && value.len() <= 1024,
                nexssh_core::i18n::sudo_invalid_password()
            );
        }
        let edits = self.edits.clone();
        match req.action {
            Action::Open => self.start_editor(req.clone(), true, password),
            Action::Save(id) | Action::ReloadSudo(id) => {
                let mut next = req.clone();
                let tx = self.tx.clone();
                self.runtime.spawn(async move {
                    let instance = next.instance.unwrap();
                    let result = if matches!(next.action, Action::ReloadSudo(_)) {
                        edits.reload_sudo_on(id, instance, password).await
                    } else {
                        edits.use_sudo_on(id, instance, password).await
                    };
                    if let Some(info) = result
                        && info.needs_password
                    {
                        next.wrong = next.password;
                        next.password = true;
                        let _ = tx.try_send(Message::EditPrompt(next));
                    }
                });
            }
            Action::Resolve(id, how) => {
                self.runtime.spawn(async move {
                    edits.resolve(id, how).await;
                });
            }
            Action::Stop(id) => {
                self.edits.stop_preserving_changes(id);
            }
        }
        Ok(())
    }

    pub(super) fn edit_line(&self, edit: EditInfo, cx: &mut Context<Self>) -> Div {
        use EditState::*;
        let id = edit.id;
        let key = match edit.state {
            Synced => "edit.opened",
            Uploading => "edit.uploading",
            Conflict => "edit.conflict",
            Denied if edit.needs_password => "edit.needsPassword",
            Denied => "edit.denied",
            Waiting => "edit.waiting",
            Failed => "edit.failed",
        };
        let status = format!(
            "{}{} · {}",
            edit.name,
            if edit.sudo { " · sudo" } else { "" },
            ui(key)
        );
        let path = PathBuf::from(&edit.local_path);
        let mut top = row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(!matches!(edit.state, Synced | Uploading), |d| {
                        d.text_color(self.c("amber"))
                    })
                    .child(status),
            )
            .child(self.btn(
                format!("copy-location-{id}"),
                "folder",
                "",
                cx,
                move |_, _, cx| cx.reveal_path(&path),
            ));
        if edit.state != Uploading {
            let req =
                self.file_request_for(edit.session_id, edit.remote_path.clone(), Action::Stop(id));
            top = top.child(
                self.btn(format!("stop-{id}"), "x", "", cx, move |v, w, cx| {
                    if v.edits.unsent(id) {
                        v.dialog(Kind::RemoteEdit(req.clone()), w, cx);
                    } else {
                        v.edits.stop_preserving_changes(id);
                    }
                }),
            );
        }
        let mut line = div().flex().flex_col().px_2().flex_shrink_0().child(top);
        if let Some(error) = &edit.error {
            line = line.child(
                div()
                    .text_xs()
                    .text_color(self.c("amber"))
                    .child(error.clone()),
            );
        }
        let action = |a: Action, name: &str, cx: &mut Context<Self>| {
            let mut req = self.file_request_for(edit.session_id, edit.remote_path.clone(), a);
            req.password =
                edit.needs_password && matches!(a, Action::Save(_) | Action::ReloadSudo(_));
            self.btn(
                format!("edit-{name}-{id}"),
                "",
                a.label(),
                cx,
                move |v, w, cx| {
                    if req.valid(v) {
                        v.dialog(Kind::RemoteEdit(req.clone()), w, cx);
                    } else {
                        v.notice = ui("gpui.editExpired").into();
                        cx.notify();
                    }
                },
            )
        };
        match edit.state {
            Conflict => line.child(
                row()
                    .flex_wrap()
                    .child(action(
                        Action::Resolve(id, Resolution::Overwrite),
                        "write",
                        cx,
                    ))
                    .child(action(
                        if edit.reload_requires_sudo {
                            Action::ReloadSudo(id)
                        } else {
                            Action::Resolve(id, Resolution::Reload)
                        },
                        "reload",
                        cx,
                    )),
            ),
            Denied => line.child(row().child(action(Action::Save(id), "sudo", cx))),
            Waiting | Failed => line.child(row().child(self.btn(
                format!("edit-retry-{id}"),
                "",
                ui("files.retry"),
                cx,
                move |v, _, _| {
                    let edits = v.edits.clone();
                    v.runtime.spawn(async move {
                        edits.retry(id).await;
                    });
                },
            ))),
            Synced | Uploading => line,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn only_offer_actions_for_the_current_state() {
        let reload = Action::Resolve(3, Resolution::Reload);
        let overwrite = Action::Resolve(3, Resolution::Overwrite);
        for state in [
            EditState::Synced,
            EditState::Denied,
            EditState::Failed,
            EditState::Waiting,
            EditState::Uploading,
            EditState::Conflict,
        ] {
            assert_eq!(
                Action::ReloadSudo(3).accepts(state),
                state == EditState::Conflict
            );
            assert_eq!(reload.accepts(state), state == EditState::Conflict);
            assert_eq!(overwrite.accepts(state), state == EditState::Conflict);
            assert_eq!(Action::Save(3).accepts(state), state == EditState::Denied);
        }
    }
}
