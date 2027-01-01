//! Privileged operations are host-rendered buttons with a fresh, explicit user decision.
use super::*;
use anyhow::{Context as _, Result, ensure};
use nexssh_extensions::Request;
use std::io::{Read, Write};

struct Target {
    core: Arc<Core>,
    session: SessionId,
    instance: u64,
    label: String,
}

impl Client {
    pub(crate) fn request_label(&self, request: &Request) -> &'static str {
        match request {
            Request::Ssh(_) => self.tr("Команда SSH…", "SSH command…"),
            Request::HttpsGet(_) => "HTTPS GET…",
            Request::HttpsPost(..) => "HTTPS POST…",
            Request::ReadFile => self.tr("Открыть файл…", "Open file…"),
            Request::SaveFile(_) => self.tr("Сохранить файл…", "Save file…"),
        }
    }

    pub(crate) fn request_extension(
        &mut self,
        owner: &str,
        request: Request,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.extension_busy
            || self.modal.is_some()
            || !self
                .extensions
                .active(owner)
                .is_some_and(|m| m.permissions.contains(request.permission()))
        {
            return;
        }
        let target = self.current().and_then(|t| {
            if !t.remote || t.status != SessionStatus::Connected {
                return None;
            }
            let server = t.server.as_ref()?;
            Some(Target {
                core: self.core.clone(),
                session: t.id,
                instance: self.core.sessions.ssh_instance(t.id)?,
                label: format!("{}@{}:{}", server.user, server.host, server.port),
            })
        });
        let owner = owner.to_owned();
        let name = owner.clone();
        let english = self.english;
        self.extension_busy = true;
        let runtime = self.runtime.handle().clone();
        cx.spawn_in(w, async move |this, cx| {
            let outcome = runtime
                .spawn(async move { perform(&name, request, target, english).await })
                .await;
            let _ = this.update_in(cx, |v, w, cx| {
                v.extension_busy = false;
                cx.notify();
                let (action, input) = match outcome {
                    Ok(Ok(Some(data))) => ("host:result", data),
                    Ok(Ok(None)) => return,
                    Ok(Err(err)) => {
                        let msg = err.to_string();
                        v.extension_result = Some(Err(format!("{owner}: {msg}")));
                        ("host:error", msg.chars().take(512).collect())
                    }
                    Err(_) => ("host:error", "Host task failed".to_owned()),
                };
                v.dispatch_extension(&owner, action, input, w, cx);
            });
        })
        .detach();
    }
}

async fn approve(owner: &str, detail: &str, english: bool) -> bool {
    let title = if english {
        "NexSSH · Allow once?"
    } else {
        "NexSSH · Разрешить один раз?"
    };
    let warning = if english {
        "This extension will receive the result."
    } else {
        "Расширение получит результат операции."
    };
    rfd::AsyncMessageDialog::new()
        .set_title(title)
        .set_description(format!("{owner}\n{warning}\n\n{detail}"))
        .set_level(rfd::MessageLevel::Warning)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        .await
        == rfd::MessageDialogResult::Yes
}

fn limited(bytes: Vec<u8>) -> Result<String> {
    ensure!(bytes.len() <= 4096, "Result exceeds 4096 bytes");
    Ok(String::from_utf8(bytes)?)
}

async fn perform(
    owner: &str,
    request: Request,
    target: Option<Target>,
    english: bool,
) -> Result<Option<String>> {
    let result = match request {
        Request::Ssh(command) => {
            let t = target.context(if english {
                "Open a connected SSH tab"
            } else {
                "Откройте подключённую вкладку SSH"
            })?;
            let detail = format!("SSH · {:?}\n\n{command}", t.label);
            if !approve(owner, &detail, english).await {
                return Ok(None);
            }
            let options = nexssh_core::exec::ExecOptions {
                timeout: Duration::from_secs(15),
                max_output: 1800,
                stdin: vec![],
            };
            let output = t
                .core
                .sessions
                .exec_on_instance(t.session, t.instance, &command, options)
                .await?;
            let text = |capture: &nexssh_core::exec::Captured| {
                let (head, tail) = capture.parts();
                let gap = if capture.omitted() > 0 { "…" } else { "" };
                format!(
                    "{}{gap}{}",
                    String::from_utf8_lossy(head),
                    String::from_utf8_lossy(&tail)
                )
            };
            limited(
                format!(
                    "exit={:?} timeout={}\n{}\n{}",
                    output.exit,
                    output.timed_out,
                    text(&output.stdout),
                    text(&output.stderr)
                )
                .into_bytes(),
            )?
        }
        Request::ReadFile => {
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_title(format!("NexSSH · {owner} · UTF-8"))
                .pick_file()
                .await
            else {
                return Ok(None);
            };
            let path = file.path().to_owned();
            if !approve(owner, &format!("READ · {:?}", path), english).await {
                return Ok(None);
            }
            tokio::task::spawn_blocking(move || -> Result<String> {
                ensure!(
                    path.symlink_metadata()?.is_file(),
                    "Expected a regular file"
                );
                let mut bytes = Vec::new();
                std::fs::File::open(path)?
                    .take(4097)
                    .read_to_end(&mut bytes)?;
                limited(bytes)
            })
            .await??
        }
        Request::SaveFile(data) => {
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_title(format!("NexSSH · {owner} · UTF-8"))
                .set_file_name("export.txt")
                .save_file()
                .await
            else {
                return Ok(None);
            };
            let path = file.path().to_owned();
            ensure!(
                path.extension().is_some_and(|ext| ext == "txt"),
                "Select a new .txt file"
            );
            if !approve(
                owner,
                &format!("CREATE · {:?}\n{} bytes", path, data.len()),
                english,
            )
            .await
            {
                return Ok(None);
            }
            tokio::task::spawn_blocking(move || {
                std::fs::File::create_new(path)?.write_all(data.as_bytes())
            })
            .await??;
            "OK".to_owned()
        }
        http => {
            let (url, body) = match http {
                Request::HttpsGet(url) => (url, None),
                Request::HttpsPost(url, body) => (url, Some(body)),
                _ => unreachable!(),
            };
            let url = url::Url::parse(&url)?;
            ensure!(
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.fragment().is_none(),
                "Expected an HTTPS URL without credentials or fragment"
            );
            let detail = match &body {
                Some(data) => {
                    ensure!(
                        data.len() <= 512 && data.bytes().all(|c| matches!(c, 32..=126)),
                        "POST body must be printable ASCII up to 512 bytes"
                    );
                    format!("POST {url}\n\n{data:?}")
                }
                None => format!("GET {url}"),
            };
            if !approve(owner, &detail, english).await {
                return Ok(None);
            }
            let client = reqwest::Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(12))
                .build()?;
            let mut response = match body {
                Some(data) => client.post(url).body(data),
                None => client.get(url),
            }
            .send()
            .await?;
            ensure!(response.status().is_success(), "HTTP {}", response.status());
            let mut bytes = vec![];
            while let Some(chunk) = response.chunk().await? {
                ensure!(
                    bytes.len() + chunk.len() <= 4096,
                    "Result exceeds 4096 bytes"
                );
                bytes.extend_from_slice(&chunk);
            }
            limited(bytes)?
        }
    };
    Ok(Some(result))
}
