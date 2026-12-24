//! Manages the optional official OpenAI tunnel runtime alongside the local MCP server.
#[path = "secure_tunnel/install.rs"]
mod install;

use crate::agents::Agents;
use nexssh_core::Core;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub source: i32,
    pub version: String,
    pub id: String,
    pub phase: &'static str,
    pub error: String,
}

pub enum Action {
    Install,
    Browse,
    Remove,
    Link(String, Zeroizing<String>),
    Stop,
    Forget,
    CancelStartup,
}

pub struct Tunnel {
    actions: Option<mpsc::Sender<Action>>,
    status: mpsc::Receiver<Status>,
    done: mpsc::Receiver<()>,
}

impl Tunnel {
    pub fn new(core: Arc<Core>, agents: Arc<Agents>, auto_start: bool) -> Self {
        let (actions, requests) = mpsc::channel();
        let (updates, status) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        std::thread::spawn(move || {
            Worker::new(core, agents).run(requests, updates, auto_start);
            let _ = finished.send(());
        });
        Self {
            actions: Some(actions),
            status,
            done,
        }
    }

    pub fn send(&self, action: Action) {
        if let Some(sender) = &self.actions {
            let _ = sender.send(action);
        }
    }

    pub fn status(&self) -> Option<Status> {
        self.status.try_iter().last()
    }

    pub fn shutdown(&mut self) {
        if self.actions.take().is_some() {
            let _ = self.done.recv_timeout(Duration::from_secs(2));
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Worker {
    core: Arc<Core>,
    agents: Arc<Agents>,
    folder: PathBuf,
    account: String,
    external: Option<PathBuf>,
    state: Status,
    running: Option<Running>,
}

impl Worker {
    fn new(core: Arc<Core>, agents: Arc<Agents>) -> Self {
        let folder = core.data_dir.join("openai-tunnel");
        let account = key_account(&core);
        let external = fs::read(folder.join("external.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Option<PathBuf>>(&bytes).ok())
            .flatten();
        let id = core
            .secrets
            .get(&account)
            .ok()
            .flatten()
            .and_then(|entry| entry.split_once('\n').map(|(id, _)| id.to_owned()))
            .unwrap_or_default();
        let mut worker = Self {
            core,
            agents,
            folder,
            account,
            external,
            running: None,
            state: Status {
                id,
                ..Default::default()
            },
        };
        worker.refresh_client();
        worker
    }

    fn managed(&self) -> PathBuf {
        self.folder.join("client")
    }

    fn refresh_client(&mut self) {
        let managed = install::executable(&self.managed());
        let (source, path) = match &self.external {
            Some(path) => (2, path.as_path()),
            None if managed.is_file() => (1, managed.as_path()),
            None => (0, managed.as_path()),
        };
        self.state.source = source;
        self.state.version.clear();
        if source != 0 {
            match install::version(path) {
                Ok(version) => self.state.version = version.to_string(),
                Err(error) => self.state.error = error.to_string(),
            }
        }
    }

    fn run(
        mut self,
        requests: mpsc::Receiver<Action>,
        updates: mpsc::Sender<Status>,
        auto_start: bool,
    ) {
        let mut published = None;
        let mut start_pending =
            auto_start && !self.state.id.is_empty() && !self.state.version.is_empty();
        loop {
            if published.as_ref() != Some(&self.state) {
                if updates.send(self.state.clone()).is_err() {
                    break;
                }
                published = Some(self.state.clone());
            }
            match requests.recv_timeout(Duration::from_millis(700)) {
                Ok(action) => {
                    if matches!(
                        action,
                        Action::Link(..)
                            | Action::Stop
                            | Action::Forget
                            | Action::Remove
                            | Action::CancelStartup
                    ) {
                        start_pending = false;
                    }
                    if matches!(action, Action::CancelStartup) {
                        continue;
                    }
                    self.state.error.clear();
                    if matches!(action, Action::Install | Action::Browse | Action::Link(..)) {
                        self.state.phase = "tunnel.working";
                        let _ = updates.send(self.state.clone());
                    }
                    if let Err(error) = self.action(action) {
                        self.state.error = error.to_string();
                    }
                    if self.running.is_none() {
                        self.state.phase = "";
                    }
                    // A canceled file picker can restore the same state as before the action.
                    published = None;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if start_pending && self.agents.status().running {
                start_pending = false;
                let id = self.state.id.clone();
                if let Err(error) = self.connect(&id, "") {
                    self.state.error = error.to_string();
                }
            }
            if let Some(running) = &mut self.running {
                let local = self.agents.status();
                if !local.running || local.url != running.local_url {
                    self.stop();
                    self.state.error = "tunnel.localChanged".into();
                } else {
                    match running.poll() {
                        Ok(phase) => self.state.phase = phase,
                        Err(error) => {
                            self.stop();
                            self.state.error = error.to_string();
                        }
                    }
                }
            }
        }
    }

    fn action(&mut self, action: Action) -> Result<()> {
        match action {
            Action::CancelStartup => {}
            Action::Install => {
                self.stop();
                let version = install::install(&self.managed())?;
                if self.external.is_some() {
                    self.set_external(None)?;
                }
                self.state.source = 1;
                self.state.version = version.to_string();
            }
            Action::Browse => {
                let Some(path) = rfd::FileDialog::new()
                    .set_title("Select the official tunnel-client executable")
                    .pick_file()
                else {
                    return Ok(());
                };
                let path = path.canonicalize()?;
                let managed = self.managed();
                if managed
                    .canonicalize()
                    .is_ok_and(|folder| path.starts_with(folder))
                {
                    return Err("tunnel.chooseManaged".into());
                }
                let version = install::version(&path)?;
                self.stop();
                self.set_external(Some(path))?;
                self.state.source = 2;
                self.state.version = version.to_string();
            }
            Action::Remove => {
                self.stop();
                if self.external.is_some() {
                    self.set_external(None)?;
                } else if self.managed().exists() {
                    fs::remove_dir_all(self.managed())?;
                }
                self.refresh_client();
            }
            Action::Link(id, key) => self.connect(id.trim(), key.trim())?,
            Action::Stop => self.stop(),
            Action::Forget => {
                self.stop();
                self.core.secrets.delete(&self.account)?;
                self.state.id.clear();
            }
        }
        Ok(())
    }

    fn set_external(&mut self, path: Option<PathBuf>) -> Result<()> {
        fs::create_dir_all(&self.folder)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.folder)?;
        serde_json::to_writer(&mut temp, &path)?;
        temp.persist(self.folder.join("external.json"))?;
        self.external = path;
        Ok(())
    }

    fn connect(&mut self, id: &str, key: &str) -> Result<()> {
        if self.running.is_some() {
            return Ok(());
        }
        if !valid_id(id) {
            return Err("tunnel.invalidId".into());
        }
        let local = self.agents.status();
        if !local.running {
            return Err("tunnel.enableAgents".into());
        }
        let stored_key = if key.is_empty() {
            Some(saved_key(&self.core, id)?.ok_or("tunnel.keyRequired")?)
        } else {
            None
        };
        let key = stored_key.as_ref().map_or(key, |value| value.as_str());
        if key.len() > 4096 || key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err("tunnel.invalidKey".into());
        }
        let path = self
            .external
            .clone()
            .unwrap_or_else(|| install::executable(&self.managed()));
        if self.state.version.is_empty() || !path.is_file() {
            return Err("tunnel.clientRequired".into());
        }
        let token = Zeroizing::new(self.agents.token_blocking(&self.core.secrets));
        if token.is_empty() {
            return Err("tunnel.enableAgents".into());
        }
        let process = Running::start(&path, &self.folder, local.url, &token, id, key)?;
        if stored_key.is_none() {
            self.core
                .secrets
                .set(&self.account, &Zeroizing::new(format!("{id}\n{key}")))?;
        }
        self.running = Some(process);
        self.state.id = id.into();
        self.state.phase = "tunnel.starting";
        Ok(())
    }

    fn stop(&mut self) {
        self.running = None;
        self.state.phase = "";
    }
}

fn key_account(core: &Core) -> String {
    format!(
        "openai-secure-mcp-tunnel:{:x}",
        Sha256::digest(core.data_dir.as_os_str().as_encoded_bytes())
    )
}

pub fn saved_key(core: &Core, id: &str) -> Result<Option<Zeroizing<String>>> {
    let entry = core.secrets.get(&key_account(core))?;
    Ok(entry
        .as_deref()
        .and_then(|value| value.split_once('\n'))
        .filter(|(stored_id, key)| !id.is_empty() && *stored_id == id && !key.is_empty())
        .map(|(_, key)| Zeroizing::new(key.to_owned())))
}

fn valid_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("tunnel_") else {
        return false;
    };
    let alphanumeric = |value: &str, length| {
        value.len() == length
            && value
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    };
    match rest.split_once('_') {
        Some((namespace, id)) => alphanumeric(namespace, 4) && alphanumeric(id, 32),
        None => alphanumeric(rest, 32),
    }
}

struct Running {
    child: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
    work: tempfile::TempDir,
    local_url: String,
    http: reqwest::blocking::Client,
    started: Instant,
    health_url: Option<url::Url>,
}

#[derive(Deserialize)]
struct Health {
    ready: bool,
    components: HealthComponents,
}

#[derive(Deserialize)]
struct HealthComponents {
    #[serde(rename = "control-plane")]
    control_plane: ControlPlane,
}

#[derive(Deserialize)]
struct ControlPlane {
    status: String,
    details: PollDetails,
}

#[derive(Deserialize)]
struct PollDetails {
    last_success: Option<String>,
    http_status: Option<u16>,
}

impl Health {
    fn phase(&self, elapsed: Duration) -> Result<&'static str> {
        let control = &self.components.control_plane;
        if control.status == "degraded" {
            if matches!(control.details.http_status, Some(401 | 403 | 404)) {
                return Err("tunnel.rejected".into());
            }
            return Ok("tunnel.waiting");
        }
        if self.ready {
            if control.status == "ok" && control.details.last_success.is_some() {
                return Ok("tunnel.ready");
            }
            return Ok(if elapsed < Duration::from_secs(45) {
                "tunnel.firstPoll"
            } else {
                "tunnel.waiting"
            });
        }
        Ok(startup_phase(elapsed))
    }
}

fn startup_phase(elapsed: Duration) -> &'static str {
    if elapsed < Duration::from_secs(15) {
        "tunnel.starting"
    } else {
        "tunnel.waiting"
    }
}

impl Running {
    fn start(
        path: &Path,
        folder: &Path,
        local_url: String,
        token: &str,
        id: &str,
        key: &str,
    ) -> Result<Self> {
        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_millis(400))
            .build()?;
        fs::create_dir_all(folder)?;
        let work = tempfile::tempdir_in(folder)?;
        let config = work.path().join("config.yaml");
        fs::File::create(&config)?.write_all(b"config_version: 1\n")?;
        #[cfg(windows)]
        let job = child_job()?;
        #[allow(unused_mut)]
        let mut child = command(path)
            .current_dir(work.path())
            .args(["run", "--config"])
            .arg(config)
            .env("CONTROL_PLANE_API_KEY", key)
            .env("CONTROL_PLANE_TUNNEL_ID", id)
            .env("MCP_SERVER_URL", &local_url)
            .env("MCP_OAUTH_DISCOVERY", "disabled")
            .env(
                "MCP_EXTRA_HEADERS",
                "Authorization: env:NEXSSH_TUNNEL_LOCAL_AUTH",
            )
            .env(
                "NEXSSH_TUNNEL_LOCAL_AUTH",
                Zeroizing::new(format!("Bearer {token}")).as_str(),
            )
            .env("HEALTH_LISTEN_ADDR", "127.0.0.1:0")
            .env("HEALTH_URL_FILE", work.path().join("health-url"))
            .spawn()?;
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::{
                Foundation::HANDLE, System::JobObjects::AssignProcessToJobObject,
            };
            // Both handles remain open for the duration of this call.
            if let Err(error) = unsafe {
                AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle()))
            } {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.into());
            }
        }
        Ok(Self {
            child,
            #[cfg(windows)]
            _job: job,
            work,
            local_url,
            http,
            started: Instant::now(),
            health_url: None,
        })
    }

    fn poll(&mut self) -> Result<&'static str> {
        if self.child.try_wait()?.is_some() {
            return Err("tunnel.exited".into());
        }
        if self.health_url.is_none()
            && let Ok(value) = fs::read_to_string(self.work.path().join("health-url"))
            && let Ok(url) = url::Url::parse(value.trim())
            && url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some()
            && url.username().is_empty()
            && url.password().is_none()
        {
            self.health_url = Some(url.join("/health?details=true")?);
        }
        // The runtime can report /readyz=200 even after OpenAI rejects its API key.
        if let Some(url) = &self.health_url
            && let Ok(response) = self.http.get(url.clone()).send()
        {
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                return Err("tunnel.healthUnsupported".into());
            }
            if response.status().is_success()
                && let Ok(health) =
                    serde_json::from_reader::<_, Health>(std::io::Read::take(response, 64 * 1024))
            {
                return health.phase(self.started.elapsed());
            }
        }
        Ok(startup_phase(self.started.elapsed()))
    }
}

#[cfg(windows)]
pub(crate) fn child_job() -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    // The unnamed job handle is owned exclusively by NexSSH. Windows stops the
    // runtime even if NexSSH terminates before the worker can clean up.
    unsafe {
        let handle = CreateJobObjectW(None, windows::core::PCWSTR::null())?;
        let owned = OwnedHandle::from_raw_handle(handle.0);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )?;
        Ok(owned)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn command(path: &Path) -> Command {
    let mut command = Command::new(path);
    // Keep host-level tunnel profiles, gateways and credentials out of this process.
    command
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in ["SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexssh_core::secrets::Secrets;

    #[test]
    fn validates_legacy_and_namespaced_tunnel_ids() {
        let suffix = "a".repeat(32);
        assert!(valid_id(&format!("tunnel_{suffix}")));
        assert!(valid_id(&format!("tunnel_a1b2_{suffix}")));
        assert!(!valid_id(&format!("tunnel_a1b_{suffix}")));
        assert!(!valid_id(&format!("tunnel_{suffix}/")));
        assert!(!valid_id(&format!("tunnel_{}", suffix.to_uppercase())));
    }

    #[test]
    fn readiness_requires_a_successful_openai_poll() {
        let snapshot = |status, details| {
            serde_json::from_value::<Health>(serde_json::json!({
                "ready": true,
                "components": {"control-plane": {"status": status, "details": details}}
            }))
            .unwrap()
        };
        assert_eq!(
            snapshot("unknown", serde_json::json!({}))
                .phase(Duration::from_secs(32))
                .unwrap(),
            "tunnel.firstPoll"
        );
        assert!(
            snapshot("degraded", serde_json::json!({"http_status": 403}))
                .phase(Duration::ZERO)
                .is_err()
        );
        assert_eq!(
            snapshot(
                "ok",
                serde_json::json!({"last_success": "2026-12-07T04:00:00Z"})
            )
            .phase(Duration::ZERO)
            .unwrap(),
            "tunnel.ready"
        );
        assert_eq!(
            snapshot("degraded", serde_json::json!({}))
                .phase(Duration::from_secs(32))
                .unwrap(),
            "tunnel.waiting"
        );
    }

    #[test]
    fn unlink_preserves_external_executable_and_saved_key() {
        let dir = tempfile::tempdir().unwrap();
        let core = Arc::new(Core::with_secrets(dir.path(), Secrets::in_memory()).unwrap());
        let mut worker = Worker::new(core.clone(), Arc::new(Agents::default()));
        let external = dir.path().join("client-fixture.exe");
        fs::write(&external, b"user-owned").unwrap();
        worker.set_external(Some(external.clone())).unwrap();
        core.secrets
            .set(&worker.account, "tunnel_123\nfixture-key")
            .unwrap();

        worker.action(Action::Remove).unwrap();
        assert!(worker.external.is_none());
        assert_eq!(fs::read(external).unwrap(), b"user-owned");
        assert!(core.secrets.has(&worker.account));
        assert_eq!(
            saved_key(&core, "tunnel_123").unwrap().unwrap().as_str(),
            "fixture-key"
        );
        assert!(saved_key(&core, "tunnel_other").unwrap().is_none());

        worker.action(Action::Forget).unwrap();
        assert!(saved_key(&core, "tunnel_123").unwrap().is_none());
    }
}
