"""Native Windows transfer windows, with two isolated loopback SFTP roots."""
import ctypes as c
from ctypes import wintypes as wt
import json
from pathlib import Path
import sys
import tempfile
import time

from profile_ui import client
from ssh_fixture import Server
from visual import capture, click, profile, user, wait_for


def windows(main):
    pid = wt.DWORD()
    user.GetWindowThreadProcessId(main, c.byref(pid))
    result = []

    @c.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def visit(hwnd, _):
        other = wt.DWORD()
        user.GetWindowThreadProcessId(hwnd, c.byref(other))
        r = wt.RECT()
        if (hwnd != main and other.value == pid.value and user.IsWindowVisible(hwnd)
                and user.GetClientRect(hwnd, c.byref(r)) and r.right >= 430):
            result.append(hwnd)
        return True

    user.EnumWindows(visit, 0)
    return result


def detach(main, out, name):
    before = set(windows(main))
    r = wt.RECT()
    user.GetClientRect(main, c.byref(r))
    time.sleep(1)
    capture(main).save(out / f"{name}-drawer.png")
    click(main, r.right - 120, 58)
    new = wait_for(lambda: set(windows(main)) - before, "No detached window")
    hwnd = new.pop()
    time.sleep(1)
    capture(hwnd).save(out / f"{name}-browser.png")
    return hwnd


def run(binary, out, temp):
    roots = [temp / "a", temp / "b"]
    a, b = [root / "home/test" for root in roots]
    for folder in [a, b]:
        (folder / "docs").mkdir(parents=True)
    for folder in ["assets", "configs", "releases"]:
        (a / folder).mkdir()
    for folder in ["archive", "logs", "snapshots"]:
        (b / folder).mkdir()
    for name, size in [("backup.tar.gz", 3000000), ("deploy.sh", 4261), ("nginx.conf", 1374)]:
        (a / name).write_bytes(b"x" * size)
    (b / "README.md").write_bytes(b"x" * 1573)
    (b / "storage.json").write_bytes(b"x" * 722)
    first, second = [Server(root) for root in roots]
    try:
        path = temp / "profile"
        profile(path, None, "settings")
        settings = path / "settings.json"
        cfg = json.loads(settings.read_text())
        cfg.update(filesOpen=True, filesWidth=380, sidebarAutoHide=False)
        settings.write_text(json.dumps(cfg))
        fixtures = [first, second]
        profiles = [dict(id=str(i), name=name, host="127.0.0.1", port=fixture.port,
                         user="test", auth="auto")
                    for i, (fixture, name) in enumerate(zip(fixtures, ["Frankfurt VPS", "Backup Node"]))]
        (path / "servers.json").write_text(json.dumps(dict(version=1, servers=profiles)))
        (path / "known_hosts").write_text("".join(
            f"[127.0.0.1]:{f.port} {f.key.get_name()} {f.key.get_base64()}\n" for f in fixtures))
        with client(binary, path, "--files", "--connect", "0", "--connect", "1") as main:
            wait_for(lambda: first.shells and second.shells, "Missing SSH sessions", 20)
            click(main, 292, 20)
            source = detach(main, out, "source")
            click(main, 426, 20)
            dest = detach(main, out, "target")
            # Five directories (including the fixture's symlink) precede backup.tar.gz.
            click(source, 84, 157 + 5 * 35)
            image = capture(source)
            click(source, image.width - 160, image.height - 26)
            image = capture(dest)
            click(dest, image.width - 56, image.height - 26)
            time.sleep(0.4)
            capture(dest).save(out / "copy-route.png")
            click(dest, 120, image.height - 41)  # Direct mode, then choose PC for the fixture.
            time.sleep(0.3)
            capture(dest).save(out / "copy-direct.png")
            click(dest, 196, image.height - 41)
            click(dest, image.width - 72, image.height - 41)
            time.sleep(2)
            capture(dest).save(out / "copy-done.png")
            wait_for(lambda: (b / "backup.tar.gz").is_file(), "Missing transfer", 12)
            assert (b / "backup.tar.gz").read_bytes() == (a / "backup.tar.gz").read_bytes()
            assert len(first.shells) == len(second.shells) == 1
            for hwnd in [source, dest]:
                user.PostMessageW(hwnd, 0x10, 0, 0)
            wait_for(lambda: not windows(main), "Detached windows did not close")
    finally:
        first.close()
        second.close()


if __name__ == "__main__":
    output = Path(sys.argv[2])
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        run(Path(sys.argv[1]).resolve(), output, Path(tmp))
