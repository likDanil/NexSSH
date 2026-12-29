"""Isolated Windows GPUI regression. Requires paramiko and Pillow."""
import ctypes as c
from ctypes import wintypes as wt
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

from ssh_fixture import Filesystem, Server, payload, wait_for

ROOT = Path(__file__).resolve().parents[2]

user = c.windll.user32
user.GetWindowThreadProcessId.argtypes = [wt.HWND, c.POINTER(wt.DWORD)]
user.GetWindowRect.argtypes = [wt.HWND, c.POINTER(wt.RECT)]
user.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]


def mark_release_seen(folder):
    notes = json.loads((ROOT / "gpui/whats-new.json").read_text(encoding="utf-8"))
    (folder / "last-release.txt").write_text(notes["version"])


def window(proc, *, include_hidden=False):
    handles = []

    @c.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def visit(hwnd, _):
        pid = wt.DWORD()
        user.GetWindowThreadProcessId(hwnd, c.byref(pid))
        rect = wt.RECT()
        if (pid.value == proc.pid and (include_hidden or user.IsWindowVisible(hwnd))
                and user.GetClientRect(hwnd, c.byref(rect)) and rect.right > 600):
            handles.append(hwnd)
        return True

    user.EnumWindows(visit, 0)
    return handles[0] if handles else None


def main():
    binary = Path(sys.argv[1]).resolve()
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    assert 1 <= count <= 32
    listed = threading.Event()
    list_folder = Filesystem.list_folder

    def observed(fs, path):
        result = list_folder(fs, path)
        if isinstance(result, list) and any(e.filename == "docs" for e in result):
            listed.set()
        return result

    Filesystem.list_folder = observed
    remote = tempfile.TemporaryDirectory()
    (Path(remote.name) / "home/test/docs").mkdir(parents=True)
    fixture = Server(Path(remote.name))
    fixture.shell_output = payload()
    try:
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            mark_release_seen(folder)
            (folder / "native-settings.json").write_text(json.dumps({
                "fontSize": 13, "theme": "black", "lineHeight": 1.25, "highlightKeywords": False,
                "autoUpdateCheck": False, "connectionRules": {"global": {"first": 1}},
                "language": "ru", "statusBar": True, "closeAction": "quit", "restoreTabs": "never"}))
            (folder / "servers.json").write_text(json.dumps({"version": 1, "servers": [{
                "id": "fixture", "name": "Font fixture", "host": "127.0.0.1",
                "port": fixture.port, "user": "first", "auth": "auto"}]}))
            (folder / "known_hosts").write_text(
                f"[127.0.0.1]:{fixture.port} {fixture.key.get_name()} {fixture.key.get_base64()}\n")
            env = dict(os.environ, NEXSSH_DATA_DIR=tmp)
            proc = subprocess.Popen([binary], env=env)
            try:
                hwnd = wait_for(lambda: window(proc), "Window not found")
                subprocess.run([binary, "--files"] + ["--connect", "fixture"] * count,
                               env=env, check=True, timeout=18)
                wait_for(lambda: len(fixture.shells) == count, "Missing SSH terminal", 25)
                assert listed.wait(10), "SFTP folder was not requested"
                wait_for(lambda: fixture.count("first") >= 2, "No server metrics", 14)
                subprocess.run([binary], env=env, check=True, timeout=18)
                assert window(proc) == hwnd
                assert proc.poll() is None
                assert len(fixture.shells) == count
                assert sum(t.is_active() for t in fixture.transports) == count
                # Only the dropped session should reconnect, even for tabs of the same server.
                dropped, *others = fixture.transports
                dropped.close()
                wait_for(lambda: len(fixture.shells) == count + 1, "SSH did not reconnect", 12)
                assert all(t.is_active() for t in others)
                assert sum(t.is_active() for t in fixture.transports) == count
                print(f"{count} SSH sessions + PTY + SFTP listing + metrics + reconnect OK")
            finally:
                handle = window(proc)
                if handle:
                    user.PostMessageW(handle, 0x10, 0, 0)
                try:
                    proc.wait(4)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
                assert proc.returncode == 0, proc.returncode
    finally:
        fixture.close()
        remote.cleanup()
        Filesystem.list_folder = list_folder


if __name__ == "__main__":
    main()
