use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use zip::{ZipWriter, write::SimpleFileOptions};

// Only the headers inspected by the package validator. No executable code.
pub fn native(dir: &Path, id: &str, stable: bool, extra: &str) -> PathBuf {
    let mut image = [0u8; 90];
    image[..2].copy_from_slice(b"MZ");
    image[60] = 64;
    image[64..70].copy_from_slice(b"PE\0\0\x64\x86");
    image[87] = 0x20;
    image[88..].copy_from_slice(&[11, 2]);
    let panel = if stable {
        "command='Test'\ndock='right'"
    } else {
        ""
    };
    let abi = if stable {
        "abi='stable-1'".to_owned()
    } else {
        format!("host_sha256='{}'", "a".repeat(64))
    };
    let manifest = format!(
        "api = 1\nid='{id}'\nname='Test'\nversion='1.0.0'\n{panel}\n{extra}\n[native]\n{abi}\ntarget='x86_64-pc-windows-msvc'\ndll_sha256='{:x}'",
        Sha256::digest(image)
    );
    let path = dir.join(format!("{id}.nexext"));
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    for (name, data) in [
        ("manifest.toml", manifest.as_bytes()),
        ("native/windows-x64.dll", image.as_slice()),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
    path
}
