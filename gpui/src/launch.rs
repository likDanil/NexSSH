//! Only GUI requests are forwarded. Installer, MCP and verification commands run in main.
use super::{Client, Context, SessionStatus, Window};
use std::path::PathBuf;

#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Request {
    folders: Vec<PathBuf>,
    servers: Vec<String>,
    files: bool,
    #[serde(default)]
    pub(super) autostart: bool,
}

impl Request {
    pub fn parse(args: Vec<String>) -> std::io::Result<Self> {
        // Explicit actions from Explorer or a shortcut always open the window.
        let mut request = Self {
            autostart: args == ["--autostart"],
            ..Default::default()
        };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let folder = match arg.as_str() {
                "--files" => {
                    request.files = true;
                    continue;
                }
                "--connect" => {
                    request.servers.push(args.next().unwrap_or_default());
                    continue;
                }
                "--cwd" => args.next(),
                _ => arg.strip_prefix("--cwd=").map(str::to_owned),
            };
            if let Some(mut path) = folder.filter(|s| !s.is_empty()) {
                // Explorer may quote a drive root with a trailing backslash.
                if cfg!(windows) && path.ends_with('"') {
                    path.pop();
                    path.push('\\');
                }
                // Resolve relative paths in the launching process, before forwarding.
                request
                    .folders
                    .push(std::path::absolute(nexssh_core::expand_tilde(&path))?);
            }
        }
        Ok(request)
    }
}

impl Client {
    pub(super) fn apply_launch(
        &mut self,
        request: Request,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if request.files {
            self.auto_files = true;
            if request.servers.is_empty()
                && request.folders.is_empty()
                && self.files.is_none()
                && self
                    .current()
                    .is_some_and(|t| t.remote && t.status == SessionStatus::Connected)
            {
                self.show_files();
            }
        }
        for id in request.servers {
            if let Some(server) = self.core.store.get(&id) {
                self.connect(Some(server), None, w, cx);
            } else {
                self.notice = self.tr("Сервер не найден", "Server not found").into();
            }
        }
        if let Some(queue) = &mut self.launch_dirs {
            queue.extend(request.folders);
        } else {
            for dir in request.folders {
                self.connect_in(None, None, Some(&dir), w, cx);
            }
        }
    }
}

#[cfg(windows)]
pub(super) use instance::{claim, listen};

#[cfg(windows)]
mod instance {
    use super::Request;
    use crate::Message;
    use anyhow::Context as _;
    use async_channel::Sender;
    use sha2::{Digest, Sha256};
    use std::{io, os::windows::io::AsRawHandle, path::Path, time::Duration};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions},
        time::{sleep, timeout},
    };
    use windows::Win32::{
        Foundation::{ERROR_PIPE_BUSY, HANDLE},
        System::{Pipes::GetNamedPipeServerProcessId, RemoteDesktop::ProcessIdToSessionId},
        UI::WindowsAndMessaging::AllowSetForegroundWindow,
    };

    const MAX_REQUEST: usize = 256 * 1024;

    pub(crate) struct Listener {
        name: String,
        pipe: NamedPipeServer,
    }

    // Windows atomically elects the first process even before Core opens the
    // profile or GPUI creates its HWND.
    pub(crate) async fn claim(dir: &Path, request: &Request) -> anyhow::Result<Option<Listener>> {
        std::fs::create_dir_all(dir)?;
        let path = dir.canonicalize()?;
        let profile = Sha256::digest(path.as_os_str().as_encoded_bytes());
        let mut session = 0;
        unsafe { ProcessIdToSessionId(std::process::id(), &mut session)? };
        let name = format!(r"\\.\pipe\NexSSH-GPUI-{session}-{profile:x}");
        timeout(Duration::from_secs(15), async {
            loop {
                // Prefer an existing listener. Only compete to become the first
                // process when there is no pipe for this profile yet.
                let mut client = match ClientOptions::new().open(&name) {
                    Ok(client) => client,
                    Err(e) if busy(&e) => {
                        sleep(Duration::from_millis(25)).await;
                        continue;
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        match ServerOptions::new()
                            .first_pipe_instance(true)
                            .reject_remote_clients(true)
                            .create(&name)
                        {
                            Ok(pipe) => return Ok(Some(Listener { name, pipe })),
                            Err(e) if e.kind() == io::ErrorKind::PermissionDenied || busy(&e) => {
                                sleep(Duration::from_millis(25)).await;
                                continue;
                            }
                            Err(e) => return Err(e.into()),
                        }
                    }
                    Err(e) => return Err(e.into()),
                };
                // A launch from Explorer can grant foreground rights to the existing UI.
                if !request.autostart {
                    let mut pid = 0;
                    unsafe {
                        GetNamedPipeServerProcessId(HANDLE(client.as_raw_handle()), &mut pid)?;
                        let _ = AllowSetForegroundWindow(pid);
                    }
                }
                let data = serde_json::to_vec(request)?;
                anyhow::ensure!(data.len() <= MAX_REQUEST, "Launch request too large");
                client
                    .write_u32(data.len() as u32)
                    .await
                    .context("Sending launch size")?;
                client
                    .write_all(&data)
                    .await
                    .context("Sending launch arguments")?;
                anyhow::ensure!(
                    client.read_u8().await.context("Waiting for NexSSH")? == 1,
                    "Launch request rejected"
                );
                return Ok(None);
            }
        })
        .await?
    }

    fn busy(e: &io::Error) -> bool {
        e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32)
    }

    pub(crate) async fn listen(Listener { name, mut pipe }: Listener, tx: Sender<Message>) {
        while !tx.is_closed() {
            let connected = pipe.connect().await.is_ok();
            // Create the next pipe before releasing this one. Overlapping the
            // handles keeps the name reserved across rapid consecutive launches.
            let next = loop {
                match ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(&name)
                {
                    Ok(next) => break next,
                    Err(e) => {
                        log::warn!("Cannot accept another launch: {e}");
                        sleep(Duration::from_secs(1)).await;
                    }
                }
            };
            if connected {
                match timeout(Duration::from_secs(2), receive(&mut pipe, &tx)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => log::warn!("Invalid launch request: {e}"),
                    Err(_) => log::warn!("Launch request timed out"),
                }
            }
            pipe = next;
        }
    }

    async fn receive(pipe: &mut NamedPipeServer, tx: &Sender<Message>) -> anyhow::Result<()> {
        let len = pipe.read_u32().await? as usize;
        anyhow::ensure!(len <= MAX_REQUEST, "Launch request too large");
        let mut data = vec![0; len];
        pipe.read_exact(&mut data).await?;
        let launch: Request = serde_json::from_slice(&data)?;
        // A delayed sign-in launch must not unhide an existing session.
        if !launch.autostart {
            tx.send(Message::Launch(launch)).await?;
        }
        pipe.write_u8(1).await?;
        // DisconnectNamedPipe discards unread bytes. Let the client read the ACK first.
        let _ = pipe.read_u8().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_only_applies_to_a_standalone_flag() {
        assert!(
            Request::parse(vec!["--autostart".into()])
                .unwrap()
                .autostart
        );
        for args in [
            vec!["--connect".into(), "--autostart".into()],
            vec!["--autostart".into(), "--cwd=.".into()],
            vec![],
        ] {
            assert!(!Request::parse(args).unwrap().autostart);
        }
    }

    #[test]
    fn resolves_folders_and_preserves_multiple_tabs() {
        let args = [
            "--cwd",
            "my dir",
            "--connect",
            "a",
            "--files",
            "--cwd=ещё",
            "--connect",
            "a",
        ];
        let request = Request::parse(args.map(str::to_owned).into()).unwrap();
        assert_eq!(request.servers, ["a", "a"]);
        assert!(request.files);
        assert_eq!(
            request.folders,
            ["my dir", "ещё"].map(|p| std::path::absolute(p).unwrap())
        );
        assert_eq!(Request::parse(vec![]).unwrap(), Request::default());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn forwards_to_one_listener_per_profile() {
        let dir = tempfile::tempdir().unwrap();
        let request = Request::default();
        let pipe = claim(dir.path(), &request).await.unwrap().unwrap();
        let (tx, rx) = async_channel::unbounded();
        let listener = tokio::spawn(listen(pipe, tx));
        let other = dir.path().join("other");
        let _separate = claim(&other, &request).await.unwrap().unwrap();
        for args in [
            vec![],
            vec!["--cwd=пример".into(), "--connect".into(), "test".into()],
        ] {
            let request = Request::parse(args).unwrap();
            assert!(claim(&other.join(".."), &request).await.unwrap().is_none());
            assert!(matches!(rx.try_recv(), Ok(crate::Message::Launch(r)) if r == request));
        }
        let sign_in = Request::parse(vec!["--autostart".into()]).unwrap();
        assert!(claim(dir.path(), &sign_in).await.unwrap().is_none());
        assert!(rx.is_empty());
        listener.abort();
        let _ = listener.await;
        assert!(claim(dir.path(), &request).await.unwrap().is_some());
    }
}
