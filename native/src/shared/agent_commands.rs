#[derive(Default)]
struct Transcript {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    truncated: bool,
}

impl AgentUi {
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

    pub fn commands_with_waiting(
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
                && (entry.tool.starts_with("s3_") || matches!(
                    entry.tool.as_str(),
                    "run_command" | crate::agents::local::TOOL
                ))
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
            if entry.tool.starts_with("s3_") {
                let _ = write!(text, "\n{}  {}", entry.tool, entry.detail);
            } else {
                let _ = write!(text, "\n$ {}", entry.detail);
            }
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
