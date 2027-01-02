mod support;
use nexssh_extensions::Registry;
use nexssh_extensions::{Block, Event};
use nexssh_extensions::{Placement, Request, Slot};

#[test]
fn stable_tree_roundtrip_and_persisted_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = Registry::load(dir.path());
    let id = "test.layout";
    registry
        .install(&support::native(dir.path(), id, true, "permissions=['ui']"))
        .unwrap();
    registry
        .attach_stable(
            id,
            std::sync::Arc::new(|request| {
                let e: Event = serde_json::from_slice(request)?;
                assert_eq!(e.app.width, 980.);
                if e.action == "dense" {
                    assert_eq!(e.state, "regular");
                }
                let state = if e.action == "dense" {
                    "dense"
                } else {
                    "regular"
                };
                Ok(
                    serde_json::json!({"state":state,"blocks":[{"mount":["home","replace",[
                        {"ui":{"repeat":"servers","children":[{"text":"{name}","click":"connect"}]}}
                    ]]}]})
                    .to_string(),
                )
            }),
        )
        .unwrap();
    assert_eq!(registry.active(id).unwrap().api, 1);
    for action in ["app:startup", "dense"] {
        let mut input = event(action, "");
        input.app.width = 980.;
        let view = registry.panel(id, input).unwrap();
        let [Block::Mount(Slot::Home, Placement::Replace, nodes)] = view.blocks.as_slice() else {
            panic!("Expected a Home mount");
        };
        assert!(matches!(nodes.as_slice(), [Block::Ui(tree)] if tree.has_click("connect")));
    }
}

#[test]
fn permissions_and_shortcuts_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::load(dir.path());
    for id in ["test.allowed", "test.denied"] {
        let permissions = if id == "test.allowed" {
            "['ui','ssh','save_file']"
        } else {
            "['ui']"
        };
        let extra =
            format!("permissions={permissions}\nshortcut='ctrl-alt-shift-m'\nevents=['startup']");
        reg.install(&support::native(dir.path(), id, true, &extra))
            .unwrap();
    }
    let handler: nexssh_extensions::StableHandler = std::sync::Arc::new(|_| {
        Ok(serde_json::json!({"state":"","blocks":[
        {"mount":["title","after",[]]},{"request":{"ssh":"uptime"}},{"request":{"save_file":"hello"}}
    ]}).to_string())
    });
    reg.attach_stable("test.denied", handler.clone()).unwrap();
    assert!(reg.attach_stable("test.allowed", handler.clone()).is_err());
    assert!(
        reg.panel("test.denied", event("open", ""))
            .unwrap_err()
            .to_string()
            .contains("Missing permission ssh")
    );
    reg.remove("test.denied").unwrap();
    reg.attach_stable("test.allowed", handler).unwrap();
    let view = reg.panel("test.allowed", event("app:startup", "")).unwrap();
    assert!(matches!(
        view.blocks.as_slice(),
        [
            Block::Mount(Slot::Title, Placement::After, _),
            Block::Request(Request::Ssh(_)),
            Block::Request(Request::SaveFile(_))
        ]
    ));
}

fn event(action: &str, input: &str) -> Event {
    Event {
        app: Default::default(),
        action: action.into(),
        input: input.into(),
        state: "ignored".into(),
        timestamp: 0,
        english: false,
        tabs: 3,
        remote: true,
    }
}

#[test]
fn panel_state_is_removed_on_uninstall() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::load(dir.path());
    let id = "test.state";
    let path = support::native(dir.path(), id, true, "");
    let handler: nexssh_extensions::StableHandler = std::sync::Arc::new(|request| {
        let e: Event = serde_json::from_slice(request)?;
        Ok(
            serde_json::json!({"blocks":[],"state":if e.input.is_empty(){e.state}else{e.input}})
                .to_string(),
        )
    });
    for _ in 0..2 {
        reg.install(&path).unwrap();
        assert!(reg.panel(id, event("open", "")).is_err());
        reg.attach_stable(id, handler.clone()).unwrap();
        assert_eq!(reg.panel(id, event("open", "")).unwrap().state, "");
        assert!(reg.panel(id, event("add", &"a".repeat(4097))).is_err());
        reg.panel(id, event("add", "item")).unwrap();
        reg = Registry::load(dir.path());
        reg.attach_stable(id, handler.clone()).unwrap();
        assert_eq!(reg.panel(id, event("open", "")).unwrap().state, "item");
        reg.remove(id).unwrap();
    }
}
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use zip::{ZipWriter, write::SimpleFileOptions};

fn package(dir: &Path, manifest: &str, code: Option<&str>) -> PathBuf {
    let path = dir.join("input.nexext");
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    let mut add = |name: &str, data: &[u8]| {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    };
    add("manifest.toml", manifest.as_bytes());
    if let Some(wat) = code {
        add("extension.wasm", &wat::parse_str(wat).unwrap());
    }
    zip.finish().unwrap();
    path
}
const UTC: &str = "api = 1\nid='test.command'\nname='Test'\nversion='1.0.0'\ncommand='Test'";
const MINT: &str = "api = 1\nid='test.theme'\nname='Test'\nversion='1.0.0'\n[colors]\nbg='#111d22'";
#[test]
fn wasm_command_lifecycle() {
    let code = r#"(module (memory (export "memory") 1) (data (i32.const 0) "ok") (func (export "nexssh_run") (param i64) (result i64) i64.const 8589934592))"#;
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::load(dir.path());
    let id = "test.command";
    reg.install(&package(dir.path(), UTC, Some(code))).unwrap();
    assert!(reg.install(&package(dir.path(), UTC, Some(code))).is_err());
    assert!(reg.run(id, 0).is_err());
    reg.toggle(id).unwrap();
    let mut reg = Registry::load(dir.path());
    assert_eq!(reg.run(id, 3661).unwrap(), "ok");
    assert_eq!(reg.run(id, 86400).unwrap(), "ok");
    reg.remove(id).unwrap();
    assert_eq!(Registry::load(dir.path()).items().count(), 0);
    reg.install(&package(dir.path(), UTC, Some(code))).unwrap();
    assert!(!reg.enabled(id));
}
#[test]
fn themes_are_exclusive_and_reversible() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::load(dir.path());
    reg.install(&package(dir.path(), MINT, None)).unwrap();
    assert_eq!(reg.color("bg"), None);
    reg.toggle("test.theme").unwrap();
    let mut reg = Registry::load(dir.path());
    assert_eq!(reg.color("bg"), Some(0x111d22));
    reg.install(&package(
        dir.path(),
        &MINT.replace("test.theme", "blue"),
        None,
    ))
    .unwrap();
    reg.toggle("blue").unwrap();
    assert!(!reg.enabled("test.theme"));
    reg.toggle("blue").unwrap();
    assert_eq!(reg.color("bg"), None);
}
#[test]
fn rejects_bad_manifests() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::load(dir.path());
    for bad in [
        MINT.replace("api = 1", "api = 2"),
        MINT.replace("test.theme", "../other"),
        MINT.replace("#111d22", "#123"),
        format!("permissions = ['ssh']\n{MINT}"),
        UTC.into(),
    ] {
        assert!(reg.install(&package(dir.path(), &bad, None)).is_err());
    }
    assert_eq!(reg.items().count(), 0);
}
#[test]
fn rejects_unavailable_capabilities_and_oversized_memory() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::load(dir.path());
    for wat in [
        r#"(module (import "host" "exec" (func)) (memory (export "memory") 1) (func (export "nexssh_run") (param i64) (result i64) i64.const 0))"#,
        r#"(module (memory (export "memory") 65) (func (export "nexssh_run") (param i64) (result i64) i64.const 0))"#,
        r#"(module (memory (export "memory") 1) (func $s) (start $s) (func (export "nexssh_run") (param i64) (result i64) i64.const 0))"#,
    ] {
        assert!(reg.install(&package(dir.path(), UTC, Some(wat))).is_err());
    }
}
#[test]
fn infinite_loop_runs_out_of_fuel() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::load(dir.path());
    reg.install(&package(dir.path(),UTC,Some(r#"(module (memory (export "memory") 1) (func (export "nexssh_run") (param i64) (result i64) (loop br 0) unreachable))"#))).unwrap();
    reg.toggle("test.command").unwrap();
    assert!(
        reg.run("test.command", 0)
            .unwrap_err()
            .to_string()
            .contains("fuel")
    );
}
