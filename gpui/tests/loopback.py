"""Isolated Windows GPUI regression. Requires paramiko and Pillow."""
import ctypes as c
from ctypes import wintypes as wt
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "native/tests"))
from terminal_fonts_ui import payload, wait_for
from files_ui import Filesystem, Server
import threading

user = c.windll.user32
user.GetWindowThreadProcessId.argtypes = [wt.HWND, c.POINTER(wt.DWORD)]
user.GetWindowRect.argtypes = [wt.HWND, c.POINTER(wt.RECT)]
user.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]


def window(proc):
    handles = []

    @c.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def visit(hwnd, _):
        pid = wt.DWORD()
        user.GetWindowThreadProcessId(hwnd, c.byref(pid))
        rect = wt.RECT()
        if pid.value == proc.pid and user.IsWindowVisible(hwnd) and user.GetClientRect(hwnd, c.byref(rect)) and rect.right > 600:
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
            (folder / "native-settings.json").write_text(json.dumps({
                "fontSize": 13, "theme": "black", "lineHeight": 1.25, "highlightKeywords": False,
                "language": "ru", "statusBar": True, "closeAction": "quit", "restoreTabs": "never"}))
            (folder / "servers.json").write_text(json.dumps({"version": 1, "servers": [{
                "id": "fixture", "name": "Font fixture", "host": "127.0.0.1",
                "port": fixture.port, "user": "first", "auth": "auto"}]}))
            (folder / "known_hosts").write_text(
                f"[127.0.0.1]:{fixture.port} {fixture.key.get_name()} {fixture.key.get_base64()}\n")
            proc = subprocess.Popen([binary, "--files"] + ["--connect", "fixture"] * count, env=dict(os.environ, NEXSSH_DATA_DIR=tmp))
            try:
                hwnd = wait_for(lambda: window(proc), "Window not found")
                wait_for(lambda: len(fixture.shells) == count, "Missing SSH terminal", 25)
                assert listed.wait(10), "SFTP folder was not requested"
                wait_for(lambda: fixture.count("first") >= 2, "No server metrics", 14)
                assert proc.poll() is None
                assert len(fixture.shells) == count
                assert sum(t.is_active() for t in fixture.transports) == count
                print(f"{count} SSH sessions + PTY + SFTP listing + metrics OK")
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
