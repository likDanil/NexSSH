"""Build a Direct extension only. Never invoke cargo or rebuild the application."""
import argparse
import hashlib
from pathlib import Path
import subprocess
import tempfile
import zipfile


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


parser = argparse.ArgumentParser()
parser.add_argument("folder", type=Path)
parser.add_argument("--sdk", type=Path, default=Path(__file__).resolve().parents[1] / "gpui/target/debug")
parser.add_argument("--output", type=Path)
args = parser.parse_args()
sdk = args.sdk.resolve()
host = sdk / "nexssh-gpui.exe"
rlib = sdk / "libnexssh_direct.rlib"
output = args.output or args.folder.with_suffix(".nexext")
if not (host.is_file() and rlib.is_file()):
    parser.error("Expected matching nexssh-gpui.exe, libnexssh_direct.rlib and deps in --sdk")
host_hash = digest(host)
native = []
for log in sorted((sdk / "build").glob("*/output")):
    for line in log.read_text(encoding="utf-8").splitlines():
        if line.startswith("cargo:rustc-link-search=native="):
            native.extend(["-L", line.split("=", 1)[1]])
with tempfile.TemporaryDirectory() as tmp:
    dll = Path(tmp) / "extension.dll"
    subprocess.run([
        "rustc", "--edition=2024", "--crate-name", "direct_plugin",
        "--crate-type=cdylib", "--target=x86_64-pc-windows-msvc",
        "--extern", f"nexssh_direct={rlib}", "-L", f"dependency={sdk / 'deps'}",
        *native,
        "-C", "debuginfo=0", "-C", "strip=debuginfo",
        str(args.folder / "lib.rs"), "-o", str(dll),
    ], check=True)
    if host_hash != digest(host):
        parser.error("Host changed during build")
    manifest = (args.folder / "manifest.toml").read_text(encoding="utf-8")
    manifest += f'''
[native]
target = "x86_64-pc-windows-msvc"
host_sha256 = "{host_hash}"
dll_sha256 = "{digest(dll)}"
'''
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=3) as archive:
        archive.writestr("manifest.toml", manifest)
        archive.write(dll, "native/windows-x64.dll")
    print(output, digest(dll))
