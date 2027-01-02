"""Build a Stable 1 plugin independently of the NexSSH executable."""
import argparse
import hashlib
from pathlib import Path
import subprocess
import tomllib
import zipfile

parser = argparse.ArgumentParser()
parser.add_argument("folder", type=Path)
parser.add_argument("--output", type=Path)
args = parser.parse_args()
folder = args.folder.resolve()
target = "x86_64-pc-windows-msvc"
cargo = folder / "Cargo.toml"
config = tomllib.loads(cargo.read_text(encoding="utf-8"))
name = config["lib"].get("name", config["package"]["name"].replace("-", "_"))
manifest = (folder / "manifest.toml").read_text(encoding="utf-8")
subprocess.run(["cargo", "build", "--release", "--manifest-path", str(cargo),
                "--target", target, "--target-dir", str(folder / "target")], check=True)
dll = (folder / "target" / target / "release" / (name + ".dll")).read_bytes()
digest = hashlib.sha256(dll).hexdigest()
manifest += f'''
[native]
abi = "stable-1"
target = "{target}"
dll_sha256 = "{digest}"
'''
from resources import collect
manifest, resources = collect(folder, manifest)
package = args.output or folder.with_suffix(".nexext")
with zipfile.ZipFile(package, "w", compression=zipfile.ZIP_DEFLATED) as archive:
    archive.writestr("manifest.toml", manifest)
    archive.writestr("native/windows-x64.dll", dll)
    for key, data in resources.items():
        archive.writestr(key, data)
print(package, digest)
