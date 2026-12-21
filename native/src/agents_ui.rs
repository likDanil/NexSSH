use crate::{
    agents::{self, ActivityStatus, Agents},
    i18n,
};
use nexssh_core::exec::ExecStream;
use std::fmt::Write;
use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
};

#[derive(Default)]
struct Transcript {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    truncated: bool,
}

pub struct AgentUi {
    pub controller: Arc<Agents>,
    pub events: mpsc::Receiver<agents::Event>,
    pub status: agents::Status,
    pub summary: String,
    pub opened: HashMap<u64, u64>,
    transcripts: HashMap<u64, Transcript>,
}
impl AgentUi {
    pub fn new(
        core: Arc<nexssh_core::Core>,
        runtime: &tokio::runtime::Runtime,
        settings: &serde_json::Value,
    ) -> Self {
        let controller = Arc::new(Agents::default());
        let (sender, events) = mpsc::channel();
        let host = agents::Host::new(core, &controller, sender);
        let _entered = runtime.enter();
        controller.init(&host, settings);
        let status = controller.status();
        Self {
            controller,
            events,
            status,
            summary: String::new(),
            opened: HashMap::new(),
            transcripts: HashMap::new(),
        }
    }

    pub fn update_status(&mut self, status: agents::Status) {
        self.transcripts
            .retain(|id, _| status.activity.iter().any(|entry| entry.id == *id));
        self.status = status;
    }

    pub fn append(&mut self, id: u64, stream: ExecStream, bytes: Vec<u8>, truncated: bool) {
        if !self.status.activity.iter().any(|entry| entry.id == id) {
            return;
        }
        let transcript = self.transcripts.entry(id).or_default();
        match stream {
            ExecStream::Stdout => transcript.stdout.extend(bytes),
            ExecStream::Stderr => transcript.stderr.extend(bytes),
        }
        transcript.truncated |= truncated;
    }

    pub fn commands(
        &self,
        session_id: u64,
        language: &str,
        waiting: impl Fn(u64) -> bool,
    ) -> String {
        let lang = i18n::resolve(language);
        let mut text = String::new();
        // Activity is stored newest first, but the transcript grows toward the bottom.
        for entry in self.status.activity.iter().rev().filter(|entry| {
            entry.session_id == Some(session_id)
                && matches!(
                    entry.tool.as_str(),
                    "run_command" | crate::agents::local::TOOL
                )
        }) {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            let status = match entry.status {
                ActivityStatus::Waiting => "agents.status.waiting",
                ActivityStatus::Running if waiting(entry.id) => "agents.status.waiting",
                ActivityStatus::Running => "agents.status.running",
                ActivityStatus::Done => "agents.status.done",
                ActivityStatus::Failed => "agents.status.failed",
                ActivityStatus::Denied => "agents.status.denied",
            };
            if let Some(at) =
                chrono::DateTime::from_timestamp_millis(entry.started_at.unwrap_or(entry.at) as i64)
            {
                let _ = write!(
                    text,
                    "{}  ",
                    at.with_timezone(&chrono::Local).format("%H:%M:%S")
                );
            }
            let _ = write!(text, "{} · {}", entry.agent, i18n::tr(status, lang));
            if let Some(code) = entry.exit_code {
                let _ = write!(
                    text,
                    " · {}",
                    i18n::tr("agents.exit", lang).replace("{code}", &code.to_string())
                );
            }
            if let Some(duration) = entry.duration_ms {
                let seconds = format!("{:.2}", duration as f64 / 1000.0);
                let _ = write!(
                    text,
                    " · {}",
                    i18n::tr("agents.elapsed", lang).replace("{seconds}", &seconds)
                );
            }
            let _ = write!(text, "\n$ {}", entry.detail);
            if let Some(output) = self.transcripts.get(&entry.id) {
                if !output.stdout.is_empty() {
                    let _ = write!(
                        text,
                        "\n{}",
                        String::from_utf8_lossy(&output.stdout).trim_end()
                    );
                }
                if !output.stderr.is_empty() {
                    let _ = write!(
                        text,
                        "\nstderr:\n{}",
                        String::from_utf8_lossy(&output.stderr).trim_end()
                    );
                }
                if output.truncated {
                    let _ = write!(text, "\n{}", i18n::tr("agents.outputTruncated", lang));
                }
            }
            if let Some(error) = &entry.error {
                let _ = write!(text, "\n{error}");
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_host_serves_authenticated_mcp_and_stops_when_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let core = Arc::new(
            nexssh_core::Core::with_secrets(dir.path(), nexssh_core::secrets::Secrets::in_memory())
                .unwrap(),
        );
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        drop(socket);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let ui = AgentUi::new(
            Arc::clone(&core),
            &runtime,
            &serde_json::json!({"agentsEnabled":true,"agentsPort":port}),
        );
        runtime.block_on(async {
            let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
            while !ui.controller.status().running {assert!(std::time::Instant::now()<deadline);tokio::time::sleep(std::time::Duration::from_millis(10)).await;}
            let client=reqwest::Client::new();let url=format!("http://127.0.0.1:{port}/mcp");
            let message=serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28","clientInfo":{"name":"native-test","version":"1"},"capabilities":{}}});
            assert_eq!(client.post(&url).json(&message).send().await.unwrap().status(),401);
            let token=ui.controller.token_blocking(&core.secrets);
            let response=client.post(&url).bearer_auth(&token).json(&message).send().await.unwrap();assert!(response.status().is_success());
            let response:serde_json::Value=response.json().await.unwrap();assert_eq!(response["result"]["serverInfo"]["name"],"nexssh");
            ui.controller.renew_token_blocking(&core.secrets);
            assert_eq!(client.post(&url).bearer_auth(&token).json(&message).send().await.unwrap().status(),401);
            let new_token=ui.controller.token_blocking(&core.secrets);
            ui.controller.apply(&serde_json::json!({"agentsEnabled":false}));assert!(!ui.controller.status().running);
            // Existing HTTP keep-alive connections are refused as well as new connections.
            if let Ok(response)=client.post(&url).bearer_auth(&new_token).json(&message).send().await {assert_eq!(response.status(),401);}
        });
    }
}
