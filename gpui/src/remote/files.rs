use super::{Command, Endpoint, LIMIT, Reply};
use crate::{Core, detached, sftp};
use anyhow::{Result, ensure};
use bytes::Bytes;
use object_store::{PutMode, path::Path};
use serde_json::json;
use std::sync::{Arc, Weak};

pub(super) struct Job {
    pub core: Arc<Core>,
    pub endpoint: Endpoint,
    pub command: Command,
    pub lease: Weak<()>,
}

impl Job {
    fn live(&self) -> bool {
        self.lease.strong_count() > 0
    }

    pub async fn run(self, data: Bytes) -> Result<Reply> {
        ensure!(self.live(), "Revoked");
        let c = &self.command;
        ensure!(!c.path.contains('\0') && c.path.len() <= 4096, "Invalid directory");
        let dir = match &self.endpoint {
            Endpoint::Bucket { root, .. } => {
                let path = Path::parse(&c.path)?;
                ensure!(path.prefix_matches(root), "Outside prefix");
                path.to_string()
            }
            Endpoint::Ssh { .. } if c.path.is_empty() => ".".to_owned(),
            _ => c.path.clone(),
        };
        if c.op == "list" {
            let (path, items) = detached::list(&self.core, self.endpoint.clone(), dir).await?;
            ensure!(self.live(), "Revoked");
            let total = items.len();
            let page = items.into_iter().skip(c.offset).take(150).collect::<Vec<_>>();
            return Ok(Reply::Json(json!({"path":path,"items":page,"total":total})));
        }
        let path = self.endpoint.child(&dir, &c.name)?;
        if c.op == "download" {
            let bytes = match &self.endpoint {
                Endpoint::Bucket { store, .. } => {
                    let key = Path::parse(&path)?;
                    let size = store.head(&key).await?.size;
                    if size > LIMIT as u64 { return Ok(Reply::Error(413)); }
                    if size == 0 { Bytes::new() } else { store.get_range(&key, 0..size).await? }
                }
                Endpoint::Ssh { id, .. } => {
                    let ssh = self.core.sessions.sftp(*id).await?;
                    let entry = ssh.stat(&path).await?;
                    ensure!(entry.kind == sftp::EntryKind::File, "Not a regular file");
                    if entry.size > LIMIT as u64 { return Ok(Reply::Error(413)); }
                    let (bytes, _) = ssh.read_part(&path, 0, LIMIT as u64 + 1).await?;
                    if bytes.len() > LIMIT { return Ok(Reply::Error(413)); }
                    bytes.into()
                }
            };
            ensure!(self.live(), "Revoked");
            return Ok(Reply::File(bytes));
        }
        if c.op != "upload" || !self.endpoint.writable() { return Ok(Reply::Error(403)); }
        match &self.endpoint {
            Endpoint::Bucket { store, .. } => {
                store.put_opts(&Path::parse(&path)?, data.into(), PutMode::Create.into()).await?;
            }
            Endpoint::Ssh { id, .. } => {
                let ssh = self.core.sessions.sftp(*id).await?;
                if ssh.target_exists(&path).await? { return Ok(Reply::Error(409)); }
                ensure!(self.live(), "Revoked");
                let mut upload = ssh.create_private(&path).await?;
                if upload.write(&data).await.is_err() || !self.live() {
                    upload.cancel().await;
                    return Ok(Reply::Error(409));
                }
                upload.finish().await?;
            }
        }
        Ok(Reply::Json(json!({})))
    }
}
