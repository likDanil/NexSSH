use std::{sync::Arc, time::Duration};

use super::{Prompt, PromptReply, SessionId, SessionManager, lock};
use crate::{
    error::{Error, Result},
    exec::{self, ExecOptions, ExecOutput, Exit, SudoCommand, SudoEvent, SudoInput},
    i18n,
};

impl SessionManager {
    /// Ask for approval of the actual sudo command. Session grants belong to one MCP caller
    /// and one live SSH connection, regardless of the ID of a tab reused after reconnecting.
    pub async fn exec_sudo_with_output(
        &self,
        id: SessionId,
        caller_key: &str,
        agent: &str,
        command: &SudoCommand,
        options: ExecOptions,
        mut on_event: impl FnMut(SudoEvent<'_>),
    ) -> Result<ExecOutput> {
        if !options.stdin.is_empty() {
            return Err(Error::invalid(i18n::sudo_no_command_input()));
        }
        let mut changes = self.live_changes();
        let (ctx, handle, gate, server_id) = {
            let live = lock(&self.shared.live);
            let entry = live.get(&id).ok_or_else(disconnected)?;
            (
                entry.ctx.upgrade().ok_or_else(disconnected)?,
                Arc::clone(&entry.handle),
                Arc::clone(&entry.sudo_gate),
                entry.server_id.clone(),
            )
        };
        let check_shared = || {
            if self
                .shared
                .store
                .get(&server_id)
                .is_none_or(|server| server.agents.is_off())
            {
                Err(Error::Denied(i18n::sudo_agent_access_denied()))
            } else {
                Ok(())
            }
        };
        check_shared()?;

        let until_disconnect = async {
            loop {
                let same_connection = lock(&self.shared.live)
                    .get(&id)
                    .is_some_and(|entry| Arc::ptr_eq(&entry.handle, &handle));
                if !same_connection || changes.changed().await.is_err() {
                    break;
                }
            }
        };
        let run = async {
            let _guard = gate.lock().await;
            loop {
                check_shared()?;
                let (grant, revision, request) = {
                    let live = lock(&self.shared.live);
                    let entry = live
                        .get(&id)
                        .filter(|entry| Arc::ptr_eq(&entry.handle, &handle))
                        .ok_or_else(disconnected)?;
                    (
                        entry.sudo_grants.get(caller_key).map(|g| g.0.clone()),
                        entry.sudo_revision,
                        Prompt::Sudo {
                            agent: agent.into(),
                            can_remember: !caller_key.is_empty(),
                            server: entry.server_name.clone(),
                            host: entry.server_address.clone(),
                            user: entry.user.clone(),
                            command: command.display(),
                        },
                    )
                };
                let automatic = grant.is_some();
                let (selected, password, remember, all) = if let Some(password) = grant {
                    (command.clone(), password, false, false)
                } else {
                    let answer = tokio::time::timeout(Duration::from_secs(300), ctx.ask(request))
                        .await
                        .map_err(|_| Error::Timeout(300))?;
                    let Some(PromptReply::Sudo {
                        command,
                        password,
                        until_disconnect,
                        all,
                    }) = answer
                    else {
                        return Err(Error::Cancelled);
                    };
                    let selected = SudoCommand::parse(&command)?
                        .ok_or_else(|| Error::invalid(i18n::sudo_single_command()))?;
                    let typed = password.as_str();
                    if typed.len() > 1024 || typed.contains(['\n', '\r', '\0']) {
                        return Err(Error::invalid(i18n::sudo_invalid_password()));
                    }
                    (
                        selected,
                        (!typed.is_empty()).then_some(password),
                        until_disconnect && !caller_key.is_empty(),
                        all,
                    )
                };
                check_shared()?;
                {
                    let live = lock(&self.shared.live);
                    let entry = live
                        .get(&id)
                        .filter(|entry| Arc::ptr_eq(&entry.handle, &handle))
                        .ok_or_else(disconnected)?;
                    if revision != entry.sudo_revision {
                        return Err(Error::Cancelled);
                    }
                }

                let secret = (!selected.non_interactive())
                    .then_some(password.as_ref())
                    .flatten();
                let mut input = SudoInput::new(secret.map(|secret| secret.as_str()));
                let remote = selected.remote_command(input.marker());
                on_event(SudoEvent::Command(&selected.display()));
                let result = exec::run_channel(
                    &handle,
                    &remote,
                    options.clone(),
                    Some(&mut input),
                    |stream, bytes| on_event(SudoEvent::Output(stream, bytes)),
                )
                .await;
                // A request for this invocation's password means sudo has not started the
                // program. An existing grant without a password can be renewed in the UI.
                let needs_password = matches!(result, Err(Error::SudoNeedsPassword));
                let accepted = result.as_ref().is_ok_and(|output| {
                    !output.timed_out
                        && output.exit.is_some()
                        && (output.exit == Some(Exit::Code(0)) || !sudo_auth_failed(output))
                });
                let sent_password = input.sent_password();
                if let Some(entry) = lock(&self.shared.live).get_mut(&id).filter(|entry| {
                    Arc::ptr_eq(&entry.handle, &handle) && entry.sudo_revision == revision
                }) {
                    if needs_password
                        || matches!(result, Err(Error::AuthFailed(_)))
                        || (!selected.non_interactive() && automatic && sent_password && !accepted)
                    {
                        entry.sudo_grants.remove(caller_key);
                    } else if remember
                        && result.as_ref().is_ok_and(|output| {
                            !output.timed_out && output.exit == Some(Exit::Code(0))
                        })
                    {
                        entry.sudo_grants.insert(
                            caller_key.into(),
                            (if sent_password { password } else { None }, all),
                        );
                    }
                }
                if !automatic || !needs_password {
                    return result;
                }
            }
        };
        tokio::select! {
            biased;
            () = until_disconnect => Err(disconnected()),
            result = run => result,
        }
    }

    /// Identify the current transport without keeping its password or connection alive.
    pub fn ssh_scope(
        &self,
        id: SessionId,
    ) -> Option<(std::sync::Weak<tokio::sync::Mutex<()>>, u64)> {
        lock(&self.shared.live)
            .get(&id)
            .map(|l| (Arc::downgrade(&l.sudo_gate), l.sudo_revision))
    }
    /// Explicit UI consent for SSH, files and sudo. A password, if needed, is still requested locally.
    pub fn grant_all_for(
        &self,
        id: SessionId,
        server: &str,
        caller: &str,
        scope: Option<&(std::sync::Weak<tokio::sync::Mutex<()>>, u64)>,
    ) -> bool {
        let mut live = lock(&self.shared.live);
        let Some(entry) = live.get_mut(&id) else {
            return false;
        };
        if caller.is_empty()
            || entry.server_id != server
            || scope.is_some_and(|(gate, rev)| {
                *rev != entry.sudo_revision || !gate.ptr_eq(&Arc::downgrade(&entry.sudo_gate))
            })
        {
            return false;
        }
        entry
            .sudo_grants
            .entry(caller.into())
            .or_insert((None, false))
            .1 = true;
        true
    }
    pub fn all_for(&self, id: SessionId, caller: &str) -> bool {
        lock(&self.shared.live)
            .get(&id)
            .and_then(|l| l.sudo_grants.get(caller))
            .is_some_and(|g| g.1)
    }
    pub fn sudo_active(&self, id: SessionId) -> bool {
        lock(&self.shared.live)
            .get(&id)
            .is_some_and(|entry| !entry.sudo_grants.is_empty())
    }

    pub fn has_sudo_for(&self, id: SessionId, caller: &str) -> bool {
        lock(&self.shared.live)
            .get(&id)
            .is_some_and(|entry| entry.sudo_grants.contains_key(caller))
    }
    pub fn revoke_sudo_for(&self, id: SessionId, caller: &str) {
        if let Some(entry) = lock(&self.shared.live).get_mut(&id)
            && entry.sudo_grants.remove(caller).is_some()
        {
            entry.agent_shells.remove(caller);
            entry.sudo_revision += 1;
        }
    }

    pub fn revoke_sudo(&self, id: SessionId) {
        if let Some(entry) = lock(&self.shared.live).get_mut(&id) {
            for owner in entry.sudo_grants.keys() {
                entry.agent_shells.remove(owner);
            }
            entry.sudo_grants.clear();
            entry.sudo_revision += 1;
        }
    }

    /// Reset the sudo grants when the sharing policy or the MCP token changes.
    pub fn revoke_server_sudo(&self, server_id: Option<&str>) {
        for entry in lock(&self.shared.live)
            .values_mut()
            .filter(|entry| server_id.is_none_or(|id| id == entry.server_id))
        {
            entry.agent_shells.clear();
            entry.sudo_grants.clear();
            entry.sudo_revision += 1;
        }
    }
}

fn disconnected() -> Error {
    Error::Disconnected(i18n::not_connected())
}

/// With one allowed password attempt, sudo can exit without issuing a second prompt.
fn sudo_auth_failed(output: &ExecOutput) -> bool {
    let (head, tail) = output.stderr.parts();
    [head, &tail].into_iter().any(|bytes| {
        String::from_utf8_lossy(bytes).lines().any(|line| {
            let line = line.trim_start();
            line.starts_with("sudo:") || line.starts_with("Sorry, try again.")
        })
    })
}
