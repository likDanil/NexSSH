"""Bundle local documentation as bounded, hash-checked UTF-8 ZIP entries."""
import hashlib
import json
from pathlib import Path
import re
import tomllib
import zipfile


def collect(folder, manifest):
    if 'agent' not in tomllib.loads(manifest):
        return manifest, {}
    root = folder / 'knowledge'
    files = {}
    total = 0
    for path in sorted(root.rglob('*')):
        if path.is_dir():
            continue
        key = path.relative_to(folder).as_posix()
        if path.is_symlink() or not path.resolve().is_relative_to(root.resolve()) or root.is_symlink():
            raise ValueError(f'Linked resource: {key}')
        if not re.fullmatch(r'knowledge/(?:[A-Za-z0-9_-][A-Za-z0-9_.-]*/)*[A-Za-z0-9_-][A-Za-z0-9_.-]*\.(md|txt|json)', key):
            raise ValueError(f'Invalid resource path: {key}')
        size = path.stat().st_size
        total += size
        if size > 2 * 1024**2 or total > 8 * 1024**2 or len(files) >= 128:
            raise ValueError('Knowledge resource budget exceeded')
        files[key] = path.read_bytes()
        files[key].decode('utf-8')
    manifest += '\n[resources]\n'
    for key, data in files.items():
        manifest += f'{json.dumps(key)} = "{hashlib.sha256(data).hexdigest()}"\n'
    if len(manifest.encode()) > 16384:
        raise ValueError('Manifest exceeds 16 KiB')
    return manifest, files


if __name__ == '__main__':
    import argparse
    parser = argparse.ArgumentParser(description='Package a knowledge-only extension')
    parser.add_argument('folder', type=Path)
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    folder = args.folder.resolve()
    text = (folder / 'manifest.toml').read_text(encoding='utf-8')
    if 'agent' not in tomllib.loads(text):
        parser.error('Expected [agent]')
    manifest, files = collect(folder, text)
    output = args.output or folder.with_suffix('.nexext')
    with zipfile.ZipFile(output, 'w', compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr('manifest.toml', manifest)
        for key, data in files.items():
            archive.writestr(key, data)
    print(output)
