use super::{Result, command};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

const REPO: &str = "https://github.com/openai/tunnel-client";
const RELEASE_API: &str = "https://api.github.com/repos/openai/tunnel-client/releases/latest";
const ARCHIVE_LIMIT: u64 = 64 * 1024 * 1024;
const RUNTIME: &str = "tunnel-client-runtime";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
}

pub fn executable(folder: &Path) -> PathBuf {
    folder.join(format!("{RUNTIME}{}", std::env::consts::EXE_SUFFIX))
}

pub fn version(path: &Path) -> Result<semver::Version> {
    let output = tempfile::tempfile()?;
    let mut child = command(path)
        .arg("--version")
        .stdout(Stdio::from(output.try_clone()?))
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("tunnel-client --version timed out".into());
        }
        thread::sleep(Duration::from_millis(25));
    };
    let mut text = String::new();
    use std::io::{Seek, SeekFrom};
    let mut output = output;
    output.seek(SeekFrom::Start(0))?;
    output.take(4096).read_to_string(&mut text)?;
    if !status.success() {
        return Err("tunnel-client --version failed".into());
    }
    let version = text
        .split_whitespace()
        .take(3)
        .find_map(|value| semver::Version::parse(value.trim_start_matches('v')).ok())
        .ok_or("Could not read the tunnel-client version")?;
    Ok(version)
}

pub fn install(folder: &Path) -> Result<semver::Version> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return Err("No official build for this CPU architecture".into()),
    };
    let os = match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "darwin",
        "linux" => "linux",
        _ => return Err("No official build for this operating system".into()),
    };
    let http = reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent("NexSSH Secure MCP Tunnel")
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(90))
        .build()?;
    let release: Release = http.get(RELEASE_API).send()?.error_for_status()?.json()?;
    let version = semver::Version::parse(
        release
            .tag_name
            .strip_prefix('v')
            .ok_or("Invalid release tag")?,
    )?;
    if !version.pre.is_empty() || !version.build.is_empty() {
        return Err("Expected a stable tunnel-client release".into());
    }
    let name = format!("{RUNTIME}-v{version}-{os}-{arch}.zip");
    let digest = release
        .assets
        .iter()
        .find(|asset| asset.name == name)
        .and_then(|asset| asset.digest.as_deref())
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("The official archive or its SHA-256 digest is missing")?;
    let url = format!("{REPO}/releases/download/v{version}/{name}");
    let mut bytes = Vec::new();
    http.get(url)
        .send()?
        .error_for_status()?
        .take(ARCHIVE_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > ARCHIVE_LIMIT
        || !digest.eq_ignore_ascii_case(&format!("{:x}", Sha256::digest(&bytes)))
    {
        return Err("The official archive failed SHA-256 verification".into());
    }
    let parent = folder.parent().ok_or("Missing tunnel-client data folder")?;
    fs::create_dir_all(parent)?;
    let staging = tempfile::tempdir_in(parent)?;
    let candidate = executable(staging.path());
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    let license_report = format!("{RUNTIME}-v{version}-{os}-{arch}-licenses.txt");
    for (name, destination) in [
        (
            candidate.file_name().unwrap().to_str().unwrap(),
            candidate.clone(),
        ),
        ("LICENSE", staging.path().join("LICENSE")),
        ("NOTICE", staging.path().join("NOTICE")),
        (&license_report, staging.path().join(&license_report)),
    ] {
        let entry = archive.by_name(name)?;
        if !entry.is_file() || entry.is_symlink() || entry.size() > ARCHIVE_LIMIT {
            return Err("Unexpected entry in tunnel-client archive".into());
        }
        let mut output = fs::File::create(destination)?;
        if io::copy(&mut entry.take(ARCHIVE_LIMIT + 1), &mut output)? > ARCHIVE_LIMIT {
            return Err("The unpacked tunnel-client entry is too large".into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&candidate, fs::Permissions::from_mode(0o755))?;
    }
    if self::version(&candidate)? != version {
        return Err("The tunnel-client version does not match the release".into());
    }
    // Keep the previous install if publishing the staged directory fails.
    let backup = tempfile::tempdir_in(parent)?;
    let previous = backup.path().join("client");
    if folder.exists() {
        fs::rename(folder, &previous)?;
    }
    if let Err(error) = fs::rename(staging.path(), folder) {
        if previous.exists() && fs::rename(&previous, folder).is_err() {
            return Err(format!(
                "Could not restore the previous client from {}",
                backup.keep().display()
            )
            .into());
        }
        return Err(error.into());
    }
    Ok(version)
}
