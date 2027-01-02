use nexssh_extensions::Registry;
use std::{
    fs,
    io::{Read, Write},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

mod support;

#[test]
fn enabled_json_cannot_grant_native_approval() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::load(root.path());
    let id = "test.direct";
    registry
        .install(&support::native(root.path(), id, false, ""))
        .unwrap();
    assert!(!registry.enabled(id));
    assert!(registry.toggle(id).is_err());
    assert!(registry.run(id, 0).is_err());
    fs::write(
        root.path().join("extensions/enabled.json"),
        r#"["test.direct"]"#,
    )
    .unwrap();
    let mut registry = Registry::load(root.path());
    assert_eq!(registry.items().next().unwrap().api, 1);
    assert!(!registry.approved(id));
    assert!(!registry.enabled(id));
    assert!(registry.direct_image(id).unwrap().starts_with(b"MZ"));
    registry.remove(id).unwrap();
    assert!(registry.direct_image(id).is_err());
}

#[test]
fn native_approval_survives_reload_until_disable_or_removal() {
    for (stable, id) in [(false, "test.direct"), (true, "test.stable")] {
        let root = tempfile::tempdir().unwrap();
        let package = support::native(root.path(), id, stable, "");
        let mut registry = Registry::load(root.path());
        registry.install(&package).unwrap();
        assert!(!registry.approved(id));
        registry.remember_native(id).unwrap();
        let mut registry = Registry::load(root.path());
        assert!(registry.approved(id));
        registry.forget_native(id).unwrap();
        assert!(!Registry::load(root.path()).approved(id));
        registry.remember_native(id).unwrap();
        registry.remove(id).unwrap();
        registry.install(&package).unwrap();
        assert!(!Registry::load(root.path()).approved(id));
    }
}

#[test]
fn stable_approval_does_not_transfer_to_edited_manifest_or_dll() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::load(root.path());
    let id = "test.stable";
    let package = support::native(root.path(), id, true, "");
    registry.install(&package).unwrap();
    registry.remember_native(id).unwrap();
    let mut zip = ZipArchive::new(fs::File::open(package).unwrap()).unwrap();
    let mut manifest = String::new();
    zip.by_name("manifest.toml")
        .unwrap()
        .read_to_string(&mut manifest)
        .unwrap();
    assert!(!manifest.contains("host_sha256"));
    let bytes = registry.direct_image(id).unwrap();
    for (spec, data) in [
        (
            manifest.replace("name='Test'", "name='Changed'"),
            bytes.as_slice(),
        ),
        (manifest, b"tampered".as_slice()),
    ] {
        let path = root.path().join("extensions/ext-test.stable.nexext");
        let mut writer = ZipWriter::new(fs::File::create(path).unwrap());
        for (name, content) in [
            ("manifest.toml", spec.as_bytes()),
            ("native/windows-x64.dll", data),
        ] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap();
        let next = Registry::load(root.path());
        assert!(!next.approved(id) || next.direct_image(id).is_err());
        assert!(registry.direct_image(id).is_err());
    }
}

#[test]
fn direct_digest_and_descriptor_are_checked_before_loading() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::load(root.path());
    let mut zip = ZipArchive::new(
        fs::File::open(support::native(root.path(), "test.direct", false, "")).unwrap(),
    )
    .unwrap();
    let mut manifest = String::new();
    zip.by_name("manifest.toml")
        .unwrap()
        .read_to_string(&mut manifest)
        .unwrap();
    for spec in [
        manifest.replace("x86_64-pc-windows-msvc", "unknown"),
        manifest.replace("api = 1", "api = 2"),
        manifest,
    ] {
        let path = root.path().join("invalid.nexext");
        let mut writer = ZipWriter::new(fs::File::create(&path).unwrap());
        writer
            .start_file("manifest.toml", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(spec.as_bytes()).unwrap();
        writer
            .start_file("native/windows-x64.dll", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"changed").unwrap();
        writer.finish().unwrap();
        assert!(registry.install(&path).is_err());
    }
    assert_eq!(registry.items().count(), 0);
}
