use super::{Access, Device, Panel, Reply};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc, time::Instant};

pub(super) const AGE: i64 = 365 * 86400;
const MAX: usize = 24;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Saved {
    pub digest: String,
    pub name: String,
    pub peer: String,
    pub access: Access,
    pub last_login: i64,
    pub expires: i64,
}

pub(super) fn secret() -> Option<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    Some(URL_SAFE_NO_PAD.encode(bytes))
}

fn digest(key: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(key.as_bytes()))
}

impl Panel {
    pub(crate) fn load(dir: &Path) -> Self {
        let path = dir.join("remote-devices.json");
        let mut panel = Self { path, ..Self::default() };
        match std::fs::read(&panel.path) {
            Ok(data) => match serde_json::from_slice::<Vec<Saved>>(&data) {
                Ok(entries) if entries.len() <= MAX => {
                    let now = Utc::now().timestamp();
                    panel.saved = entries.into_iter().filter(|d| d.expires > now).collect();
                }
                _ => panel.store_failed = true,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => panel.store_failed = true,
        }
        panel
    }

    // Commit atomically before enabling a new device or reporting a successful revoke.
    fn save_devices(&mut self, mut entries: Vec<Saved>) -> Result<()> {
        ensure!(!self.store_failed, "Cannot read device list");
        let now = Utc::now().timestamp();
        entries.retain(|d| d.expires > now);
        ensure!(entries.len() <= MAX, "Device limit reached");
        let mut file = tempfile::NamedTempFile::new_in(self.path.parent().unwrap_or(Path::new(".")))?;
        serde_json::to_writer(&mut file, &entries)?;
        file.as_file().sync_all()?;
        file.persist(&self.path)?;
        self.saved = entries;
        self.error.clear();
        Ok(())
    }

    pub(super) fn remember_current(&mut self) -> Result<()> {
        let key = secret().ok_or_else(|| anyhow::anyhow!("Cannot create device key"))?;
        let d = self.device.as_ref().ok_or_else(|| anyhow::anyhow!("No pairing request"))?;
        let now = Utc::now().timestamp();
        let id = digest(&key);
        let mut entries = self.saved.clone();
        entries.push(Saved {
            digest: id.clone(), name: d.name.clone(), peer: d.peer.clone(),
            access: self.grant, last_login: now, expires: now + AGE,
        });
        self.save_devices(entries)?;
        if let Some(d) = &mut self.device {
            d.saved_id = Some(id);
            d.issue_key = Some(key);
        }
        Ok(())
    }

    pub(super) fn forget(&mut self, id: &str) -> bool {
        let mut entries = self.saved.clone();
        entries.retain(|d| d.digest != id);
        if let Err(e) = self.save_devices(entries) {
            self.error = e.to_string();
            return false;
        }
        if self.device.as_ref().is_some_and(|d| d.saved_id.as_deref() == Some(id)) {
            self.device = None;
        }
        true
    }

    pub(super) fn resume(&mut self, key: &str, peer: &str, now: Instant) -> Reply {
        if key.len() != 43 { return Reply::Error(401); }
        let id = digest(key);
        let time = Utc::now().timestamp();
        let Some(index) = self.saved.iter().position(|d| d.digest == id && d.expires > time)
            else { return Reply::Error(401); };
        if let Some(d) = &mut self.device {
            if d.saved_id.as_ref() != Some(&id) || d.peer != peer { return Reply::Error(409); }
            d.last = now;
            return Reply::Json(json!({"token":d.token}));
        }
        let (Some(token), Ok(random)) = (secret(), getrandom::u64()) else { return Reply::Error(503); };
        let mut entries = self.saved.clone();
        entries[index].peer = peer.to_owned();
        entries[index].last_login = time;
        if let Err(e) = self.save_devices(entries) {
            self.error = e.to_string();
            return Reply::Error(503);
        }
        let Some(saved) = self.saved.iter().find(|d| d.digest == id) else { return Reply::Error(401); };
        self.device = Some(Device {
            token: token.clone(), code: format!("{:06}", random % 1_000_000),
            name: saved.name.clone(), peer: peer.to_owned(), created: now, last: now,
            access: Some(saved.access), lease: Arc::new(()), saved_id: Some(id), issue_key: None,
        });
        Reply::Json(json!({"token":token}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remember_requires_approval_and_persists_only_the_digest() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = Panel::load(dir.path());
        let now = Instant::now();
        let Reply::Json(pair) = panel.pair("phone", now) else { panic!() };
        panel.remember = true;
        panel.grant.terminal = true;
        assert!(panel.saved.is_empty());
        panel.decide(pair["code"].as_str().unwrap(), true);
        let key = panel.device.as_mut().unwrap().issue_key.take().unwrap();
        assert!(!std::fs::read_to_string(&panel.path).unwrap().contains(&key));
        panel.stop();
        let mut panel = Panel::load(dir.path());
        assert!(matches!(panel.resume(&"x".repeat(43), "phone", now), Reply::Error(401)));
        let Reply::Json(login) = panel.resume(&key, "new-ip", now) else { panic!() };
        assert_ne!(pair["token"], login["token"]);
        let device = panel.authenticate(login["token"].as_str().unwrap(), "new-ip", now).unwrap();
        let access = device.access.unwrap();
        assert!(access.terminal && !access.files && !access.approvals);
        let lease = Arc::downgrade(&device.lease);
        assert!(matches!(panel.resume(&key, "other", now), Reply::Error(409)));
        assert!(panel.forget(&digest(&key)));
        assert!(lease.upgrade().is_none());
        assert!(matches!(Panel::load(dir.path()).resume(&key, "phone", now), Reply::Error(401)));
    }
}
