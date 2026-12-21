//! Permission to execute commands on this computer. A full grant exists only in this process
//! and is tied to the first local tab it uses.
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use nexssh_core::exec::{Captured, ExecOutput, ExecStream, Exit};
use nexssh_core::{AgentAccess, LocalCommand, SessionId};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::watch;

pub(crate) const TOOL: &str = "run_local_command";
pub(crate) const MCP_TARGET: &str = "nexssh:local-windows";
pub(crate) const DISABLED: &str =
    "Local AI access is off. The user can set it in NexSSH Settings → AI agents.";
pub(crate) const REVOKED: &str =
    "Local AI access changed or its tab closed. The command was stopped.";

#[derive(Clone, Copy, Default)]
pub(crate) struct Scope {
    pub mode: AgentAccess,
    pub tab: Option<SessionId>,
    pub revision: u64,
    saved: AgentAccess,
}

impl Scope {
    fn covers(self, revision: u64, tab: SessionId) -> bool {
        self.revision == revision && self.tab == Some(tab) && !self.mode.is_off()
    }
}

#[derive(Default)]
struct State {
    scope: Scope,
    trusted_agents: HashSet<String>,
}

#[derive(Default)]
pub(crate) struct Access(watch::Sender<State>);

impl Access {
    pub fn scope(&self) -> Scope {
        self.0.borrow().scope
    }

    pub fn granted(&self, tab: SessionId, key: &str) -> bool {
        let state = self.0.borrow();
        state.scope.tab == Some(tab) && state.trusted_agents.contains(key)
    }
    pub fn forget(&self, tab: SessionId, key: &str) {
        self.0
            .send_if_modified(|s| s.scope.tab == Some(tab) && s.trusted_agents.remove(key));
    }

    pub fn choose(&self, mode: AgentAccess) {
        self.0.send_modify(|state| {
            let s = &mut state.scope;
            if mode != AgentAccess::Allow {
                s.saved = mode;
            }
            s.mode = mode;
            s.tab = None;
            s.revision += 1;
            state.trusted_agents.clear();
        });
    }

    pub fn reset(&self) {
        self.0.send_modify(|state| {
            let s = &mut state.scope;
            s.mode = s.saved;
            s.revision += 1;
            state.trusted_agents.clear();
        });
    }

    pub fn close(&self, tab: SessionId) {
        self.0.send_if_modified(|state| {
            let s = &mut state.scope;
            if s.tab != Some(tab) {
                return false;
            }
            s.tab = None;
            s.mode = s.saved;
            s.revision += 1;
            state.trusted_agents.clear();
            true
        });
    }

    pub fn claim(&self, revision: u64, tab: SessionId) -> Result<(), String> {
        let mut allowed = false;
        self.0.send_if_modified(|state| {
            let s = &mut state.scope;
            if s.revision != revision || s.mode.is_off() || s.tab.is_some_and(|id| id != tab) {
                return false;
            }
            allowed = true;
            s.tab.replace(tab).is_none()
        });
        if allowed { Ok(()) } else { Err(REVOKED.into()) }
    }

    pub fn requires_confirmation(
        &self,
        revision: u64,
        tab: SessionId,
        agent_key: Option<&str>,
    ) -> Result<bool, String> {
        let state = self.0.borrow();
        if !state.scope.covers(revision, tab) {
            return Err(REVOKED.into());
        }
        Ok(state.scope.mode == AgentAccess::Ask
            && !agent_key.is_some_and(|key| state.trusted_agents.contains(key)))
    }

    pub fn remember(&self, revision: u64, tab: SessionId, agent_key: &str) {
        self.0.send_if_modified(|state| {
            state.scope.covers(revision, tab)
                && state.scope.mode == AgentAccess::Ask
                && state.trusted_agents.insert(agent_key.to_owned())
        });
    }

    pub fn launch(
        &self,
        revision: u64,
        tab: SessionId,
        command: &mut Command,
    ) -> Result<Process, String> {
        let s = self.0.borrow();
        if !s.scope.covers(revision, tab) {
            return Err(REVOKED.into());
        }
        // Keep the scope locked until the child is in its job.
        Process::spawn(command)
    }

    pub async fn revoked(&self, revision: u64) {
        let mut changes = self.0.subscribe();
        let _ = changes
            .wait_for(|state| state.scope.revision != revision)
            .await;
    }
}

pub(crate) struct Target {
    pub id: SessionId,
    pub shell: LocalCommand,
    pub title: String,
}

impl Target {
    pub fn location(&self, cwd: &std::path::Path) -> String {
        if self.shell.args.len() == 4 && self.shell.args[2] == "--cd" {
            return self.shell.args[3].clone();
        }
        cwd.display().to_string()
    }

    pub fn directory(&self) -> std::io::Result<PathBuf> {
        if let Some(path) = self.shell.cwd.as_ref().filter(|p| p.is_dir()) {
            return Ok(path.clone());
        }
        if let Some(path) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
            let path = PathBuf::from(path);
            if path.is_dir() {
                return Ok(path);
            }
        }
        std::env::current_dir()
    }

    pub fn command(&self, text: &str, cwd: &std::path::Path) -> Result<Command, String> {
        let path = nexssh_core::local::find_program(&self.shell.program)
            .ok_or_else(|| format!("Local shell not found: {}", self.shell.program.display()))?;
        let name = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let mut command = Command::new(&path);
        match name.as_str() {
            "powershell" | "pwsh" => {
                if self.shell.args.iter().any(|arg| {
                    !matches!(
                        arg.to_ascii_lowercase().as_str(),
                        "-nologo" | "-noprofile" | "-noninteractive"
                    )
                }) {
                    return Err("Select a PowerShell profile without custom execution arguments for AI commands.".into());
                }
                // Encode the whole script so Windows argument parsing preserves quotes and lines.
                use base64::Engine;
                let script = format!(
                    "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n\
                     $OutputEncoding = [Console]::OutputEncoding\n{text}"
                );
                let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
                command
                    .args(&self.shell.args)
                    .args(["-NonInteractive", "-EncodedCommand"])
                    .arg(base64::engine::general_purpose::STANDARD.encode(utf16));
            }
            #[cfg(windows)]
            "cmd" => {
                if !self.shell.args.is_empty() {
                    return Err("Select the Command Prompt profile without custom arguments for AI commands.".into());
                }
                command
                    .args(["/d", "/s", "/c"])
                    .raw_arg(format!("\"chcp 65001 >nul & {text}\""));
            }
            "bash" | "sh" | "zsh" | "fish" => {
                if self.shell.args.iter().any(|arg| {
                    !matches!(
                        arg.as_str(),
                        "-i" | "-l" | "--login" | "--norc" | "--noprofile"
                    )
                }) {
                    return Err("Select a shell profile without custom execution arguments for AI commands.".into());
                }
                command
                    .args(self.shell.args.iter().filter(|arg| arg.as_str() != "-i"))
                    .args(["-c", text]);
            }
            "wsl"
                if self.shell.args.len() == 4
                    && self.shell.args[0] == "-d"
                    && self.shell.args[2] == "--cd" =>
            {
                command
                    .args(&self.shell.args)
                    .args(["--exec", "sh", "-c", text]);
            }
            _ => {
                return Err(format!(
                    "The selected local shell ({name}) has no supported command mode."
                ));
            }
        };
        command
            .envs(self.shell.env.iter().map(|(key, value)| (key, value)))
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        Ok(command)
    }
}

pub(crate) struct Process {
    child: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

impl Process {
    fn spawn(command: &mut Command) -> Result<Self, String> {
        #[cfg(windows)]
        let job = {
            require_standard_user()?;
            crate::secure_tunnel::child_job().map_err(|e| e.to_string())?
        };
        let child = command
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| e.to_string())?;
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::{
                Foundation::HANDLE, System::JobObjects::AssignProcessToJobObject,
            };
            let handle = child
                .raw_handle()
                .ok_or("The local command exited before it started.")?;
            unsafe { AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(handle)) }
                .map_err(|error| error.to_string())?;
        }
        Ok(Self {
            child,
            #[cfg(windows)]
            _job: job,
        })
    }

    pub async fn capture(
        mut self,
        timeout: Duration,
        capacity: usize,
        mut emit: impl FnMut(ExecStream, &[u8]),
    ) -> Result<ExecOutput, String> {
        let mut stdout = self
            .child
            .stdout
            .take()
            .ok_or("Local stdout is unavailable.")?;
        let mut stderr = self
            .child
            .stderr
            .take()
            .ok_or("Local stderr is unavailable.")?;
        let mut result = ExecOutput {
            stdout: Captured::new(capacity),
            stderr: Captured::new(capacity),
            exit: None,
            timed_out: false,
        };
        let read = async {
            let (mut out, mut err) = ([0; 8192], [0; 8192]);
            let (mut out_open, mut err_open) = (true, true);
            while out_open || err_open {
                tokio::select! {
                    n = stdout.read(&mut out), if out_open => {
                        let n = n?;
                        out_open = n != 0;
                        if out_open {
                            result.stdout.push(&out[..n]);
                            emit(ExecStream::Stdout, &out[..n]);
                        }
                    }
                    n = stderr.read(&mut err), if err_open => {
                        let n = n?;
                        err_open = n != 0;
                        if err_open {
                            result.stderr.push(&err[..n]);
                            emit(ExecStream::Stderr, &err[..n]);
                        }
                    }
                }
            }
            self.child.wait().await
        };
        match tokio::time::timeout(timeout, read).await {
            Ok(Ok(status)) => result.exit = status.code().map(|code| Exit::Code(code as u32)),
            Ok(Err(err)) => return Err(err.to_string()),
            Err(_) => {
                result.timed_out = true;
                let _ = self.child.start_kill();
            }
        }
        Ok(result)
    }
}

pub(crate) fn check_environment() -> Result<(), String> {
    #[cfg(windows)]
    return require_standard_user();
    #[cfg(not(windows))]
    Err("Local AI commands are available only in the Windows build.".into())
}

#[cfg(windows)]
fn require_standard_user() -> Result<(), String> {
    use std::mem::size_of_val;
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut raw = HANDLE::default();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut written = 0;
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw).map_err(|e| e.to_string())?;
        let _token = OwnedHandle::from_raw_handle(raw.0);
        GetTokenInformation(
            raw,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of_val(&elevation) as u32,
            &mut written,
        )
        .map_err(|e| e.to_string())?;
    }
    if elevation.TokenIsElevated != 0 {
        return Err("Run NexSSH as a standard Windows user to allow local AI commands.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_the_only_granted_tab_revokes_full_access() {
        let access = Access::default();
        assert_eq!(access.scope().mode, AgentAccess::Off);
        assert!(access.claim(0, 1).is_err());
        access.choose(AgentAccess::Ask);
        access.choose(AgentAccess::Allow);
        let scope = access.scope();
        assert!(access.claim(scope.revision, 1).is_ok());
        assert!(access.claim(scope.revision, 2).is_err());
        access.close(2);
        assert_eq!(access.scope().mode, AgentAccess::Allow);
        access.close(1);
        assert_eq!(access.scope().mode, AgentAccess::Ask);
        assert_eq!(access.scope().tab, None);
        assert!(access.claim(scope.revision, 1).is_err());
    }

    #[test]
    fn changing_access_allows_binding_to_the_newly_selected_tab() {
        let access = Access::default();
        access.choose(AgentAccess::Ask);
        let old = access.scope().revision;
        access.claim(old, 1).unwrap();
        access.choose(AgentAccess::Allow);
        let current = access.scope().revision;
        access.claim(current, 2).unwrap();
        assert!(access.claim(old, 1).is_err());
        access.close(1);
        assert_eq!(access.scope().tab, Some(2));
        access.close(2);
        assert_eq!(access.scope().mode, AgentAccess::Ask);
    }

    #[test]
    fn approval_is_scoped_to_the_agent_session_and_current_tab() {
        let access = Access::default();
        access.choose(AgentAccess::Ask);
        let first = access.scope().revision;
        access.claim(first, 1).unwrap();
        assert!(
            access
                .requires_confirmation(first, 1, Some("agent-1"))
                .unwrap()
        );

        access.remember(first, 1, "agent-1");
        assert!(
            !access
                .requires_confirmation(first, 1, Some("agent-1"))
                .unwrap()
        );
        assert!(
            access
                .requires_confirmation(first, 1, Some("agent-2"))
                .unwrap()
        );
        assert!(access.requires_confirmation(first, 1, None).unwrap());
        assert!(
            access
                .requires_confirmation(first, 2, Some("agent-1"))
                .is_err()
        );

        access.close(1);
        let next = access.scope().revision;
        access.claim(next, 2).unwrap();
        access.remember(first, 1, "agent-1");
        assert!(
            access
                .requires_confirmation(next, 2, Some("agent-1"))
                .unwrap()
        );

        access.remember(next, 2, "agent-1");
        access.reset();
        let reset = access.scope().revision;
        assert!(
            access
                .requires_confirmation(reset, 2, Some("agent-1"))
                .unwrap()
        );
    }

    #[tokio::test]
    async fn changing_the_mode_revokes_commands_waiting_for_approval() {
        let access = Access::default();
        access.choose(AgentAccess::Ask);
        let scope = access.scope();
        access.claim(scope.revision, 1).unwrap();
        access.choose(AgentAccess::Off);
        tokio::time::timeout(Duration::from_secs(1), access.revoked(scope.revision))
            .await
            .unwrap();
        let mut command = Command::new("program-that-must-not-be-launched");
        assert!(
            matches!(access.launch(scope.revision, 1, &mut command), Err(message) if message == REVOKED)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_local_shell_keeps_streams_and_exit_status_separate() {
        let target = Target {
            id: 1,
            shell: LocalCommand::parse("/bin/sh", Some(std::path::Path::new("/"))).unwrap(),
            title: "Test shell".into(),
        };
        let mut command = target
            .command(
                "printf out; printf err >&2; exit 7",
                &target.directory().unwrap(),
            )
            .unwrap();
        let access = Access::default();
        access.choose(AgentAccess::Allow);
        let scope = access.scope();
        access.claim(scope.revision, target.id).unwrap();
        let mut events = Vec::new();
        let output = access
            .launch(scope.revision, target.id, &mut command)
            .unwrap()
            .capture(Duration::from_secs(5), 1024, |stream, bytes| {
                events.push((stream, bytes.to_vec()));
            })
            .await
            .unwrap();
        assert_eq!(output.stdout.parts().0, b"out");
        assert_eq!(output.stderr.parts().0, b"err");
        assert_eq!(output.exit, Some(Exit::Code(7)));
        assert!(
            events
                .iter()
                .any(|(s, b)| matches!(s, ExecStream::Stdout) && b == b"out")
        );
        assert!(
            events
                .iter()
                .any(|(s, b)| matches!(s, ExecStream::Stderr) && b == b"err")
        );
    }
}
