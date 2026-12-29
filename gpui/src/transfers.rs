//! A drop passes a file reference, never credentials, to the target window.
//! Only the receiver chooses a route and publishes the completed file.
use crate::{Core, SessionId, buckets, sftp};
use anyhow::{Context as _, Result, bail, ensure};
use futures_util::TryStreamExt;
use nexssh_core::exec::{ExecOptions, ExecStream, Exit};
use object_store::{PutMode, WriteMultipart, path::Path as Key};
use std::{
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

#[derive(Clone)]
pub(super) enum Endpoint {
    Ssh { id: SessionId, host: String, port: u16, user: String, direct: bool },
    Bucket { store: buckets::Store, root: Key, writable: bool },
}

impl Endpoint {
    pub fn writable(&self) -> bool {
        !matches!(self, Self::Bucket { writable: false, .. })
    }

    pub fn can_send(&self, dest: &Self) -> bool {
        match (self, dest) {
            (Self::Ssh { id: a, direct: true, .. },
             Self::Ssh { id: b, host, user, direct: true, .. }) =>
                a != b && valid_host(host) && valid_user(user),
            _ => false,
        }
    }

    pub fn child(&self, folder: &str, name: &str) -> Result<String> {
        ensure!(!name.is_empty() && name != "." && name != ".."
            && !name.contains(['/', '\\', '\0']) && !name.chars().any(char::is_control),
            "Invalid file name");
        match self {
            Self::Ssh { .. } => Ok(sftp::join(folder, name)),
            Self::Bucket { root, .. } => {
                let key = buckets::join(&Key::parse(folder)?, name)?;
                ensure!(key.prefix_matches(root), "Outside S3 prefix");
                Ok(key.to_string())
            }
        }
    }
}

fn valid_host(host: &str) -> bool {
    !host.is_empty() && !host.starts_with('-') &&
        host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
}

fn valid_user(user: &str) -> bool {
    !user.is_empty() && !user.starts_with('-') &&
        user.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

#[derive(Clone)]
pub(super) struct File {
    pub endpoint: Endpoint,
    pub title: String,
    pub path: String,
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Route { Auto, Direct, Relay }

#[derive(Default)]
pub(super) struct Progress {
    pub sent: AtomicU64,
    pub relay: AtomicBool,
}

impl File {
    pub async fn copy(&self, core: &Core, dest: &Endpoint, folder: &str,
                      route: Route, progress: &Progress) -> Result<()> {
        ensure!(dest.writable(), "Read-only bucket");
        let path = dest.child(folder, &self.name)?;
        let direct = self.endpoint.can_send(dest);
        ensure!(direct || route != Route::Direct, "Direct SSH unavailable");
        match dest {
            Endpoint::Ssh { id, .. } => {
                let ssh = core.sessions.sftp(*id).await?;
                ensure!(!ssh.target_exists(&path).await?, "File already exists");
                let mut random = [0u8; 48];
                getrandom::fill(&mut random).map_err(|_| anyhow::anyhow!("Random source unavailable"))?;
                let stage = sftp::join(folder, &format!(".nexssh-{}.part", hex(&random[..16])));
                let mut owned = false;
                let result = async {
                    let mut verified = false;
                    if route != Route::Relay && direct {
                        let mut marker = ssh.create_private(&stage).await?;
                        owned = true;
                        marker.write(&random[16..]).await?;
                        marker.finish().await?;
                        verified = self.direct(core, dest, &stage, &hex(&random[16..]), progress).await?;
                        if !verified {
                            ensure!(route == Route::Auto, "Direct SSH unavailable");
                            ssh.remove_file(&stage).await?;
                            owned = false;
                        }
                    }
                    if !verified {
                        let mut sink = ssh.create_private(&stage).await?;
                        owned = true;
                        if let Err(error) = self.relay(core, Sink::Sftp(&mut sink), progress).await {
                            sink.cancel().await;
                            return Err(error);
                        }
                        sink.finish().await?;
                    }
                    ensure!(ssh.stat(&stage).await?.size == self.size, "Size mismatch");
                    ensure!(!ssh.target_exists(&path).await?, "File already exists");
                    ssh.rename(&stage, &path).await?;
                    Ok(())
                }.await;
                if owned && result.is_err() {
                    let _ = ssh.remove_file(&stage).await;
                }
                result
            }
            Endpoint::Bucket { store, .. } => {
                let key = Key::parse(&path)?;
                vacant(store, &key).await?;
                if self.size <= 8 * 1024 * 1024 {
                    let mut data = Vec::with_capacity(self.size as usize);
                    self.relay(core, Sink::Memory(&mut data), progress).await?;
                    store.put_opts(&key, data.into(), PutMode::Create.into()).await?;
                } else {
                    let chunk = self.size.div_ceil(9900).max(8 * 1024 * 1024);
                    ensure!(chunk <= 128 * 1024 * 1024, "Object too large");
                    let mut writer = WriteMultipart::new_with_chunk_size(
                        store.put_multipart(&key).await?, chunk as usize);
                    let result = async {
                        self.relay(core, Sink::S3(&mut writer), progress).await?;
                        vacant(store, &key).await
                    }.await;
                    if let Err(error) = result {
                        let _ = writer.abort().await;
                        return Err(error);
                    }
                    writer.finish().await?;
                }
                Ok(())
            }
        }
    }

    // The script is static. Job fields are JSON data on stdin, never shell words.
    // Only a pre-flight rejection allows automatic fallback.
    async fn direct(&self, core: &Core, dest: &Endpoint, stage: &str, nonce: &str,
                    progress: &Progress) -> Result<bool> {
        let Endpoint::Ssh { id, .. } = &self.endpoint else { bail!("Expected SSH source") };
        let Endpoint::Ssh { host, port, user, .. } = dest else { bail!("Expected SSH target") };
        let job = serde_json::to_string(&(host, port, user, &self.path, stage, self.size, nonce))?;
        let script = format!("{}\nprint(transfer(json.loads({})), flush=True)\n",
            include_str!("transfers/direct.py"), serde_json::to_string(&job)?);
        let options = ExecOptions {
            stdin: script.into_bytes(), timeout: Duration::from_secs(24 * 3600), max_output: 4096,
        };
        let mut line = Vec::new();
        let mut ready = false;
        let result = core.sessions.exec_with_output(*id, "python3 -I -", options, |stream, data| {
            if matches!(stream, ExecStream::Stdout) {
                for &byte in data {
                    if byte == b'\n' {
                        if line == b"READY" {
                            ready = true;
                        } else if ready && let Some(n) = std::str::from_utf8(&line).ok()
                            .and_then(|s| s.parse::<u64>().ok()) {
                            progress.sent.store(n.min(self.size), Ordering::Relaxed);
                        }
                        line.clear();
                    } else if line.len() < 64 {
                        line.push(byte);
                    }
                }
            }
        }).await?;
        let (start, end) = result.stdout.parts();
        let output = [start, end.as_slice()].concat();
        if !ready && (output.ends_with(b"UNAVAILABLE\n") || result.exit == Some(Exit::Code(127))) {
            return Ok(false);
        }
        ensure!(ready && result.exit == Some(Exit::Code(0)) && output.ends_with(b"VERIFIED\n"),
            "Direct SSH transfer failed or could not be verified");
        progress.sent.store(self.size, Ordering::Relaxed);
        Ok(true)
    }

    async fn read(&self, core: &Core, mut pipe: DuplexStream) -> Result<()> {
        match &self.endpoint {
            Endpoint::Ssh { id, .. } => {
                let ssh = core.sessions.sftp(*id).await?;
                ssh.read_into(&self.path, self.size, &mut pipe, &AtomicBool::new(false)).await?;
            }
            Endpoint::Bucket { store, root, .. } => {
                let key = Key::parse(&self.path)?;
                ensure!(key.prefix_matches(root), "Outside S3 prefix");
                let mut stream = store.get(&key).await?.into_stream();
                while let Some(bytes) = stream.try_next().await? {
                    pipe.write_all(&bytes).await?;
                }
            }
        }
        Ok(())
    }

    async fn relay(&self, core: &Core, mut sink: Sink<'_>, progress: &Progress) -> Result<()> {
        progress.relay.store(true, Ordering::Relaxed);
        let (tx, mut rx) = tokio::io::duplex(512 * 1024);
        let receive = async {
            let mut buf = vec![0; 128 * 1024];
            let mut total = 0u64;
            loop {
                let n = rx.read(&mut buf).await?;
                if n == 0 { break; }
                total = total.checked_add(n as u64).context("Invalid size")?;
                ensure!(total <= self.size, "File grew during transfer");
                match &mut sink {
                    Sink::Memory(bytes) => bytes.extend_from_slice(&buf[..n]),
                    Sink::Sftp(file) => file.write(&buf[..n]).await?,
                    Sink::S3(writer) => {
                        writer.wait_for_capacity(2).await?;
                        writer.write(&buf[..n]);
                    }
                }
                progress.sent.store(total, Ordering::Relaxed);
            }
            ensure!(total == self.size, "Short read");
            Ok::<(), anyhow::Error>(())
        };
        tokio::try_join!(self.read(core, tx), receive)?;
        Ok(())
    }
}

enum Sink<'a> {
    Sftp(&'a mut sftp::Upload),
    S3(&'a mut WriteMultipart),
    Memory(&'a mut Vec<u8>),
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn vacant(store: &buckets::Store, key: &Key) -> Result<()> {
    match store.head(key).await {
        Err(object_store::Error::NotFound { .. }) => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => bail!("Object already exists"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Endpoint, File, Progress, Route, valid_host, valid_user};
    use crate::{Core, buckets};
    use object_store::{memory::InMemory, path::Path as Key};
    use std::sync::Arc;

    #[test]
    fn validate_cross_host_arguments() {
        for host in ["-V", "a@b", "a;true", "a\nb", ""] {
            assert!(!valid_host(host));
        }
        assert!(valid_host("2001:db8::1") && valid_user("deploy-1"));
        assert!(!valid_user("-o") && !valid_user("root;"));
    }

    #[tokio::test]
    async fn bucket_relay_respects_prefix_size_and_existing_files() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let core = Core::with_secrets(dir.path(), nexssh_core::secrets::Secrets::in_memory())?;
        let store: buckets::Store = Arc::new(InMemory::new());
        let endpoint = Endpoint::Bucket { store: store.clone(), root: Key::parse("data")?, writable: true };
        assert!(endpoint.child("outside", "file").is_err());
        assert!(endpoint.child("data", "../file").is_err());
        let src = Key::parse("data/a")?;
        let dest = Key::parse("data/copy/a")?;
        for size in [0, 1024, 9 * 1024 * 1024] {
            let bytes = vec![37u8; size];
            store.put(&src, bytes.clone().into()).await?;
            let mut file = File { endpoint: endpoint.clone(), name: "a".into(),
                title: "test".into(), path: src.to_string(), size: size as u64 };
            let copy = |f: File| {
                let endpoint = endpoint.clone();
                let core = &core;
                async move { f.copy(core, &endpoint, "data/copy", Route::Auto, &Progress::default()).await }
            };
            copy(file.clone()).await?;
            assert_eq!(store.get(&dest).await?.bytes().await?.as_ref(), bytes);
            assert!(copy(file.clone()).await.is_err());
            store.delete(&dest).await?;
            file.size += 1;
            assert!(copy(file).await.is_err());
            assert!(store.head(&dest).await.is_err());
        }
        Ok(())
    }
}
