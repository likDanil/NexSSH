"""python extensions/pack.py my-command [output.nexext]"""
import pathlib
import sys
import zipfile

folder = pathlib.Path(sys.argv[1])
output = pathlib.Path(sys.argv[2]) if len(sys.argv) > 2 else folder.with_suffix(".nexext")
files = {"manifest.toml": (folder / "manifest.toml").read_bytes()}
if (folder / "Cargo.toml").exists():
    wasm = folder / "target/wasm32-unknown-unknown/release" / (folder.name + ".wasm")
    files["extension.wasm"] = wasm.read_bytes()
with zipfile.ZipFile(output, "w") as archive:
    for name, data in files.items():
        archive.writestr(zipfile.ZipInfo(name), data)
print(output)
