use nexssh_extensions::{Registry, knowledge::Binding};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};
use zip::{ZipWriter, write::SimpleFileOptions};
mod support;

fn archive(root: &Path, path: &str, data: &str, hash: &str, extra: &str) -> PathBuf {
    let manifest = format!(
        r#"api=1
id="test.docs"
name="Docs"
version="1.0.0"
permissions=["agents"]
[agent]
title="Hardware"
description="Local reference"
[agent.options]
extra="Additional documentation"
{extra}
[resources]
"{path}"="{hash}"
"#
    );
    let output = root.join("docs.nexext");
    let mut zip = ZipWriter::new(File::create(&output).unwrap());
    for (key, value) in [("manifest.toml", manifest.as_str()), (path, data)] {
        zip.start_file(key, SimpleFileOptions::default()).unwrap();
        zip.write_all(value.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    output
}
#[test]
fn profiles_require_opt_in_and_filter_documents() {
    let root = tempfile::tempdir().unwrap();
    let data = format!("Тест\n{}", "я".repeat(9000));
    let hash = format!("{:x}", Sha256::digest(data.as_bytes()));
    let file = archive(root.path(), "knowledge/extra/manual.md", &data, &hash, "");
    let mut registry = Registry::load(root.path());
    registry.install(&file).unwrap();
    assert_eq!(registry.agent_profiles().count(), 0);
    registry.toggle("test.docs").unwrap();
    let mut registry = Registry::load(root.path());
    let (_, spec) = registry.agent_profiles().next().unwrap();
    let mut b = Binding::default();
    assert!(spec.query(&b, None, None, 0).is_err());
    b.revision = spec.revision.clone();
    let name = Some("extra/manual.md");
    assert!(spec.query(&b, name, None, 0).is_err());
    assert_eq!(
        spec.query(&b, None, Some("ТЕСТ"), 0).unwrap()["matches"],
        serde_json::json!([])
    );
    b.options.insert("extra".into());
    assert_eq!(
        spec.query(&b, None, Some("тест"), 0).unwrap()["matches"][0]["line"],
        1
    );
    let mut read = String::new();
    loop {
        let page = spec.query(&b, name, None, read.len()).unwrap();
        read.push_str(page["content"].as_str().unwrap());
        if page["next"].is_null() {
            break;
        }
        assert_eq!(page["next"], read.len());
    }
    assert_eq!(read, data);
    assert!(spec.query(&b, name, None, 1).is_err());
    registry.toggle("test.docs").unwrap();
    assert_eq!(registry.agent_profiles().count(), 0);
}
#[test]
fn rejects_unverified_resources_and_executable_declarations_in_data_packages() {
    let dir = tempfile::tempdir().unwrap();
    let hash = format!("{:x}", Sha256::digest(b"test"));
    let mut registry = Registry::load(dir.path());
    for (path, text, extra) in [
        ("knowledge/../test.md", "test", ""),
        ("knowledge/test.md", "changed", ""),
        ("other.md", "test", ""),
        (
            "knowledge/test.md",
            "test",
            "[agent.tools.info]\ndescription='Info'\ncommand='date'",
        ),
    ] {
        let pkg = archive(dir.path(), path, text, &hash, extra);
        assert!(registry.install(&pkg).is_err());
    }
}
#[test]
fn tool_needs_permission_and_option() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::load(dir.path());
    let config = "permissions=['agents']\n[agent]\ntitle='Device'\ndescription='Info'\n[agent.options]\nextra='More'\n[agent.tools.clock]\ndescription='Time'\ncommand='date'\noption='extra'";
    let id = "test.device";
    assert!(
        reg.install(&support::native(dir.path(), id, true, config))
            .is_err()
    );
    reg.install(&support::native(
        dir.path(),
        id,
        true,
        &config.replace("['agents']", "['agents','ssh']"),
    ))
    .unwrap();
    let spec = reg.items().next().unwrap().agent.as_ref().unwrap();
    let mut b = Binding {
        revision: spec.revision.clone(),
        ..Default::default()
    };
    assert!(spec.tool(&b, "clock").is_none());
    b.options.insert("extra".into());
    assert_eq!(spec.tool(&b, "clock").unwrap().command, "date");
    b.revision.clear();
    assert!(spec.tool(&b, "clock").is_none());
}
