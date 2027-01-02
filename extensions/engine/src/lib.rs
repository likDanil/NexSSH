//! Local packages. The registry retains metadata only, never a live guest.
pub mod knowledge;
mod native;
mod panels;
pub use native::StableHandler;
pub use nexssh_sdk::canvas as paint;
mod runtime;
use anyhow::{Context, Result, ensure};
pub use nexssh_sdk::{AppContext, Block, Dock, Event, Native, Placement, Request, Slot, Ui, View};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Read, Seek, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use zip::ZipArchive;

const MODULE_LIMIT: u64 = 512 * 1024;
const PACKAGE_LIMIT: u64 = MODULE_LIMIT + 32768;
const DIRECT_LIMIT: u64 = 128 * 1024 * 1024;
const DIRECT_ENTRY: &str = "native/windows-x64.dll";

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DirectSpec {
    pub target: String,
    #[serde(default)]
    pub host_sha256: String,
    #[serde(default)]
    pub abi: Option<String>,
    pub dll_sha256: String,
    #[serde(skip)]
    fingerprint: String,
}

impl DirectSpec {
    pub fn stable(&self) -> bool {
        self.abi.as_deref() == Some("stable-1")
    }
}

fn validate_image(spec: &DirectSpec, bytes: &[u8]) -> Result<()> {
    use sha2::{Digest, Sha256};
    ensure!(
        format!("{:x}", Sha256::digest(bytes)) == spec.dll_sha256,
        "Direct DLL checksum mismatch"
    );
    ensure!(
        bytes.len() >= 64 && bytes.starts_with(b"MZ"),
        "Expected a PE DLL"
    );
    let offset = u32::from_le_bytes(bytes[60..64].try_into()?) as usize;
    let header = bytes
        .get(offset..)
        .filter(|s| s.len() >= 26)
        .context("Invalid PE offset")?;
    ensure!(
        header.starts_with(b"PE\0\0\x64\x86")
            && header[23] & 0x20 != 0
            && header[24..26] == [0x0b, 2],
        "Expected an x64 PE32+ DLL"
    );
    Ok(())
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: semver::Version,
    pub api: u32,
    pub native: Option<DirectSpec>,
    pub agent: Option<knowledge::AgentSpec>,
    #[serde(default)]
    resources: BTreeMap<String, String>,
    #[serde(default)]
    pub permissions: BTreeSet<String>,
    #[serde(default)]
    pub events: BTreeSet<String>,
    pub shortcut: Option<String>,
    pub command: Option<String>,
    pub dock: Option<Dock>,
    #[serde(default)]
    colors: BTreeMap<String, String>,
}

fn member<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str, limit: u64) -> Result<Vec<u8>> {
    let file = zip.by_name(name)?;
    ensure!(file.size() <= limit, "{name} too large");
    let mut buffer = Vec::new();
    file.take(limit + 1).read_to_end(&mut buffer)?;
    ensure!(buffer.len() as u64 <= limit, "{name} too large");
    Ok(buffer)
}

fn parse<R: Read + Seek>(source: R, load_code: bool) -> Result<(Manifest, Vec<u8>)> {
    let mut zip = ZipArchive::new(source)?;
    let raw = member(&mut zip, "manifest.toml", 16384)?;
    let mut m: Manifest = toml::from_str(std::str::from_utf8(&raw)?)?;
    let stable = m.native.as_ref().is_some_and(DirectSpec::stable);
    ensure!(
        !m.permissions.contains("canvas") || (stable && m.permissions.contains("ui")),
        "Canvas requires ui and Stable DLL"
    );
    let standalone = m.agent.is_some() && m.native.is_none();
    ensure!(
        m.agent.is_some() == m.permissions.contains("agents")
            && (m.agent.is_some() || m.resources.is_empty()),
        "Agent profile and agents permission required together"
    );
    if let Some(profile) = &mut m.agent {
        ensure!(
            m.api == 1
                && (standalone || stable)
                && zip.len() == 1 + usize::from(stable) + m.resources.len(),
            "Invalid agent package"
        );
        profile.load(
            &mut zip,
            &raw,
            &m.resources,
            stable && m.permissions.contains("ssh"),
        )?;
    }
    // Normalize the unpublished type numbers without changing approval fingerprints.
    match (m.api, m.native.is_some(), m.dock.is_some()) {
        (1, _, _) => {}
        (2 | 3, false, true) | (4, true, _) => m.api = 1,
        _ => anyhow::bail!("Unsupported extension API"),
    }
    ensure!(
        !m.events.contains("data") || m.permissions.contains("data"),
        "Missing data permission"
    );
    ensure!(
        !m.events.contains("shortcut") || m.shortcut.is_some(),
        "Missing shortcut"
    );
    ensure!(
        m.dock.is_none() || m.command.is_some(),
        "Panel requires a command"
    );
    ensure!(
        standalone
            || m.dock.is_some()
            || (m.permissions.is_empty() && m.events.is_empty() && m.shortcut.is_none()),
        "Panel required"
    );
    ensure!(
        stable || (!m.permissions.contains("data") && !m.events.contains("data")),
        "Data requires Stable DLL"
    );
    ensure!(
        m.permissions.iter().all(|p| matches!(
            p.as_str(),
            "ui" | "canvas" | "agents" | "data" | "ssh" | "https" | "read_file" | "save_file"
        )),
        "Unknown permission"
    );
    ensure!(
        m.events.iter().all(|p| matches!(
            p.as_str(),
            "startup"
                | "tabs"
                | "session"
                | "layout"
                | "data"
                | "shortcut"
                | "files"
                | "settings"
                | "focus"
                | "terminal"
                | "dialog"
        )),
        "Unknown subscription"
    );
    if let Some(key) = &m.shortcut {
        ensure!(
            key.strip_prefix("ctrl-alt-shift-")
                .is_some_and(|c| c.len() == 1 && c.as_bytes()[0].is_ascii_lowercase()),
            "Expected ctrl-alt-shift-<a-z>"
        );
    }
    ensure!(
        (1..=64).contains(&m.id.len())
            && m.id.split('.').all(|part| !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')),
        "Invalid extension ID"
    );
    for label in std::iter::once(&m.name).chain(m.command.iter()) {
        ensure!(
            !label.trim().is_empty()
                && label.chars().count() <= 64
                && !label.contains(char::is_control),
            "Invalid label"
        );
    }
    if standalone {
        ensure!(
            m.command.is_none()
                && m.dock.is_none()
                && m.colors.is_empty()
                && m.permissions.len() == 1
                && m.events.is_empty()
                && m.shortcut.is_none(),
            "Knowledge packages contain only agent data"
        );
        return Ok((m, Vec::new()));
    }
    if let Some(spec) = &mut m.native {
        use sha2::{Digest, Sha256};
        // The raw manifest includes the digest of the only executable member.
        spec.fingerprint = format!("{:x}", Sha256::digest(&raw));
        ensure!(spec.abi.is_none() || stable, "Unsupported native ABI");
        ensure!(
            m.colors.is_empty()
                && m.command.is_some() == stable
                && m.dock.is_some() == stable
                && zip.len() == 2 + m.resources.len()
                && zip.index_for_name(DIRECT_ENTRY).is_some(),
            "Invalid Direct package"
        );
        let valid_hash = |h: &str| {
            h.len() == 64
                && h.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        ensure!(
            spec.target == "x86_64-pc-windows-msvc"
                && valid_hash(&spec.dll_sha256)
                && if stable {
                    spec.host_sha256.is_empty()
                } else {
                    valid_hash(&spec.host_sha256)
                },
            "Invalid Direct build descriptor"
        );
        let code = if load_code {
            let bytes = member(&mut zip, DIRECT_ENTRY, DIRECT_LIMIT)?;
            validate_image(spec, &bytes)?;
            bytes
        } else {
            Vec::new()
        };
        return Ok((m, code));
    }
    ensure!(
        m.command.is_some() == m.colors.is_empty(),
        "Choose either colors or command"
    );
    for (key, value) in &m.colors {
        ensure!(
            matches!(
                key.as_str(),
                "frame"
                    | "bg"
                    | "surface"
                    | "elevated"
                    | "hover"
                    | "active"
                    | "input"
                    | "border"
                    | "border-soft"
                    | "control-border"
                    | "text"
                    | "text-2"
                    | "text-3"
                    | "primary"
                    | "primary-text"
                    | "scrollbar"
                    | "scrollbar-hover"
            ),
            "Unknown color {key}"
        );
        ensure!(
            value.len() == 7
                && value.starts_with('#')
                && value[1..].bytes().all(|c| c.is_ascii_hexdigit()),
            "Expected #RRGGBB"
        );
    }
    ensure!(
        zip.len() == 1 + usize::from(m.command.is_some()),
        "Unexpected package contents"
    );
    let code = if m.command.is_some() {
        ensure!(
            zip.index_for_name("extension.wasm").is_some(),
            "Missing extension.wasm"
        );
        if load_code {
            member(&mut zip, "extension.wasm", MODULE_LIMIT)?
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    Ok((m, code))
}

#[derive(Clone)]
pub struct Registry {
    dir: PathBuf,
    items: BTreeMap<String, Manifest>,
    enabled: BTreeSet<String>,
    approvals: BTreeMap<String, String>,
    stable_handlers: BTreeMap<String, StableHandler>,
    colors: BTreeMap<String, u32>,
    pub warnings: Vec<String>,
}

impl Registry {
    pub fn load(data: &Path) -> Self {
        let mut registry = Self {
            dir: data.join("extensions"),
            items: Default::default(),
            enabled: Default::default(),
            approvals: Default::default(),
            stable_handlers: Default::default(),
            colors: Default::default(),
            warnings: vec![],
        };
        if let Err(e) = registry.scan() {
            registry.warnings.push(e.to_string())
        }
        registry
    }
    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("ext-{id}.nexext"))
    }
    fn scan(&mut self) -> Result<()> {
        if !self.dir.try_exists()? {
            return Ok(());
        }
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|v| v.to_str()) != Some("nexext") {
                continue;
            }
            let read = || -> Result<Manifest> {
                ensure!(
                    path.symlink_metadata()?.is_file()
                        && path.metadata()?.len() <= DIRECT_LIMIT + knowledge::BUDGET + 32768,
                    "Invalid package"
                );
                let (m, _) = parse(fs::File::open(&path)?, false)?;
                ensure!(
                    m.native.is_some()
                        || m.agent.is_some()
                        || path.metadata()?.len() <= PACKAGE_LIMIT,
                    "Package too large"
                );
                ensure!(self.path(&m.id) == path, "Package name mismatch");
                Ok(m)
            };
            match read() {
                Ok(m) => {
                    self.items.insert(m.id.clone(), m);
                }
                Err(e) => self.warnings.push(format!("{}: {e}", path.display())),
            }
        }
        let state = self.dir.join("enabled.json");
        if state.try_exists()? {
            let ids: BTreeSet<String> = serde_json::from_slice(&fs::read(state)?)?;
            let mut theme = false;
            for id in ids {
                if let Some(m) = self.items.get(&id) {
                    if m.native.is_some() {
                        continue;
                    }
                    if !m.colors.is_empty() && std::mem::replace(&mut theme, true) {
                        continue;
                    }
                    self.enabled.insert(id);
                }
            }
        }
        self.refresh();
        self.load_approvals()?;
        Ok(())
    }
    fn refresh(&mut self) {
        self.colors.clear();
        for id in &self.enabled {
            for (key, hex) in &self.items[id].colors {
                self.colors
                    .insert(key.clone(), u32::from_str_radix(&hex[1..], 16).unwrap());
            }
        }
    }
    pub fn color(&self, key: &str) -> Option<u32> {
        self.colors.get(key).copied()
    }
    pub fn items(&self) -> impl Iterator<Item = &Manifest> {
        self.items.values()
    }
    pub fn enabled(&self, id: &str) -> bool {
        self.enabled.contains(id) || self.stable_handlers.contains_key(id)
    }
    pub fn active(&self, id: &str) -> Option<&Manifest> {
        self.items.get(id).filter(|_| self.enabled(id))
    }
    pub fn install(&mut self, path: &Path) -> Result<()> {
        let info = path.metadata()?;
        ensure!(
            info.is_file() && info.len() <= DIRECT_LIMIT + knowledge::BUDGET + 32768,
            "Expected a bounded package"
        );
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(DIRECT_LIMIT + knowledge::BUDGET + 32769)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= DIRECT_LIMIT + knowledge::BUDGET + 32768,
            "Package too large"
        );
        let (m, code) = parse(Cursor::new(&bytes), true)?;
        ensure!(
            m.native.is_some() || m.agent.is_some() || bytes.len() as u64 <= PACKAGE_LIMIT,
            "Package too large"
        );
        ensure!(!self.items.contains_key(&m.id), "Already installed");
        if m.command.is_some() && m.native.is_none() {
            runtime::execute(
                &code,
                if m.dock.is_some() {
                    runtime::Call::Panel(None)
                } else {
                    runtime::Call::Command(None)
                },
            )?;
        }
        fs::create_dir_all(&self.dir)?;
        let mut tmp = NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(&bytes)?;
        // Clear any stale grant left by a manually deleted package.
        self.forget_native(&m.id)?;
        self.save(self.enabled.clone())?;
        tmp.persist_noclobber(self.path(&m.id))?;
        self.items.insert(m.id.clone(), m);
        Ok(())
    }
    /// Only read bytes for the manifest the UI actually showed to the user.
    pub fn direct_image(&self, id: &str) -> Result<Vec<u8>> {
        let item = self
            .items
            .get(id)
            .filter(|m| m.native.is_some())
            .context("Unknown Direct extension")?;
        let file = fs::File::open(self.path(id))?;
        ensure!(
            file.metadata()?.len() <= DIRECT_LIMIT + knowledge::BUDGET + 32768,
            "Package too large"
        );
        let (actual, image) = parse(file, true)?;
        ensure!(&actual == item, "Direct package changed");
        Ok(image)
    }
    fn save(&mut self, ids: BTreeSet<String>) -> Result<()> {
        let mut tmp = NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(&mut tmp, &ids)?;
        tmp.persist(self.dir.join("enabled.json"))?;
        self.enabled = ids;
        self.refresh();
        Ok(())
    }
    pub fn toggle(&mut self, id: &str) -> Result<()> {
        let item = self.items.get(id).context("Unknown extension")?;
        ensure!(
            item.native.is_none(),
            "Native extensions require explicit approval"
        );
        let mut next = self.enabled.clone();
        if !next.remove(id) {
            if let Some(shortcut) = &item.shortcut {
                ensure!(
                    !next
                        .iter()
                        .chain(self.stable_handlers.keys())
                        .any(|other| self.items[other].shortcut.as_ref() == Some(shortcut)),
                    "Shortcut already in use"
                );
            }
            if !item.colors.is_empty() {
                next.retain(|other| self.items[other].colors.is_empty());
            }
            next.insert(id.to_owned());
        }
        self.save(next)
    }
    pub fn remove(&mut self, id: &str) -> Result<()> {
        ensure!(self.items.contains_key(id), "Unknown extension");
        self.forget_native(id)?;
        if self.enabled(id) {
            self.toggle(id)?;
        }
        let state = self.state_path(id);
        if state.try_exists()? {
            fs::remove_file(state)?;
        }
        fs::remove_file(self.path(id))?;
        self.items.remove(id);
        Ok(())
    }
    pub fn run(&self, id: &str, now: i64) -> Result<String> {
        ensure!(self.enabled(id), "Disabled extension");
        let (m, code) = parse(fs::File::open(self.path(id))?, true)?;
        ensure!(
            m.command.is_some() && m.dock.is_none() && m == self.items[id],
            "Invalid command"
        );
        runtime::execute(&code, runtime::Call::Command(Some(now)))
    }
}
