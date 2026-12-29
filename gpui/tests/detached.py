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
    image = capture(hwnd)
    image.save(out / f"{name}-browser.png")
    check_caption_icons(image)
    check_corners(hwnd)
    return hwnd


def check_caption_icons(image):
    # Click targets can still work when an SVG is invisible.
    for offset, button in [(115, "minimize"), (69, "maximize"), (23, "close")]:
        x = image.width - offset
        low, high = image.crop((x - 10, 13, x + 10, 33)).convert("L").getextrema()
        assert high - low >= 32, f"Missing {button} icon in file window"


def check_corners(hwnd, maximized=False):
    # Inspect the native window shape, including any invisible frame offsets.
    gdi = c.windll.gdi32
    gdi.CreateRectRgn.restype = c.c_void_p
    region = c.c_void_p(gdi.CreateRectRgn(0, 0, 0, 0))
    assert region
    try:
        kind = user.GetWindowRgn(hwnd, region)
        if maximized:
            assert kind == 0, "Maximized window is still clipped"
            return
        assert kind == 3, "Missing rounded file window region"
        frame, client, origin = wt.RECT(), wt.RECT(), wt.POINT()
        assert user.GetWindowRect(hwnd, c.byref(frame))
        assert user.GetClientRect(hwnd, c.byref(client))
        assert user.ClientToScreen(hwnd, c.byref(origin))
        left, top = origin.x - frame.left, origin.y - frame.top
        right, bottom = left + client.right - 1, top + client.bottom - 1
        for x in (left, right):
            for y in (top, bottom):
                assert not gdi.PtInRegion(region, x, y), "Square corner"
            assert gdi.PtInRegion(region, x, (top + bottom) // 2), "Clipped side"
        for y in (top, bottom):
            assert gdi.PtInRegion(region, (left + right) // 2, y), "Clipped edge"
    finally:
        gdi.DeleteObject(region)


def frame_controls(hwnd):
    def bounds():
        rect = wt.RECT()
        assert user.GetClientRect(hwnd, c.byref(rect))
        return rect

    def hit(x, y, code):
        point = wt.POINT(x, y)
        assert user.ClientToScreen(hwnd, c.byref(point))
        user.PostMessageW(hwnd, 512, 0, (y << 16) | x)
        pos = (point.y << 16) | (point.x & 65535)
        wait_for(lambda: user.SendMessageW(hwnd, 132, 0, pos) == code,
                 f"Unexpected Windows frame target at {x}, {y}")

    # Caption, resize handles and the interactive area must remain distinct.
    rect = bounds()
    check_corners(hwnd)
    hit(3, 3, 13)
    hit(rect.right - 4, rect.bottom - 4, 17)
    hit(234, 22, 2)
    hit(rect.right - 23, 22, 1)
    click(hwnd, rect.right - 69, 22)
    wait_for(lambda: user.IsZoomed(hwnd), "Could not maximize file window")
    check_corners(hwnd, maximized=True)
    click(hwnd, bounds().right - 69, 22)
    wait_for(lambda: not user.IsZoomed(hwnd), "Could not restore file window")
    wait_for(lambda: bounds().right == rect.right, "Frame size not restored")
    check_corners(hwnd)
    click(hwnd, rect.right - 115, 22)
    wait_for(lambda: user.IsIconic(hwnd), "Could not minimize file window")
    user.ShowWindow(hwnd, 9)
    wait_for(lambda: not user.IsIconic(hwnd), "Could not restore minimized file window")
    time.sleep(0.3)
    click(hwnd, bounds().right - 23, 22)
    wait_for(lambda: not user.IsWindow(hwnd), "Custom close did not close file window")


def exercise_drag(source, dest):
    # Use a native pointer only on an interactive runner with both windows visible.
    user.SetWindowPos(dest, 0, 344, 190, 0, 0, 1)
    user.SetWindowPos(source, 0, 14, 42, 0, 0, 1)
    time.sleep(0.4)
    start, end = wt.POINT(88, 329), wt.POINT(555, 202)
    user.ClientToScreen(source, c.byref(start))
    user.ClientToScreen(dest, c.byref(end))
    user.WindowFromPoint.argtypes = [wt.POINT]
    user.WindowFromPoint.restype = wt.HWND
    if user.WindowFromPoint(start) != source or user.WindowFromPoint(end) != dest:
        return False
    if not user.SetCursorPos(start.x, start.y):
        return False
    time.sleep(0.2)
    user.mouse_event(2, 0, 0, 0, 0)
    try:
        time.sleep(0.25)
        if user.GetAsyncKeyState(1) >= 0:
            return False
        for step in range(1, 11):
            user.SetCursorPos(start.x + (end.x - start.x) * step // 10,
                              start.y + (end.y - start.y) * step // 10)
            time.sleep(0.04)
    finally:
        user.mouse_event(4, 0, 0, 0, 0)
    time.sleep(0.45)
    return True



def both_windows(main, source, dest, out):
    from PIL import ImageGrab
    # Capture only the in-app desktop area on interactive runners.
    point = wt.POINT(0, 0)
    user.ClientToScreen(main, c.byref(point))
    rect = wt.RECT()
    user.GetClientRect(main, c.byref(rect))
    x, y = max(0, point.x), max(0, point.y)
    width = min(point.x + rect.right, user.GetSystemMetrics(0))
    height = min(point.y + rect.bottom, user.GetSystemMetrics(1) - 48)
    if width - x < 860 or height - y < 580:
        return
    # Fit both native frames inside the visible client area. Put the destination in front.
    user.PostMessageW(main, 512, 0, (20 << 16) | 24)
    user.SetWindowPos(source, 0, x + 18, y + 52, 548, 520, 0)
    user.SetWindowPos(dest, 0, width - 564, height - 522, 548, 506, 0)
    user.SetCursorPos(x + 27, y + 20)
    time.sleep(0.75)
    for i in range(x + 4, width, 32):
        for j in range(y + 4, height, 32):
            if user.WindowFromPoint(wt.POINT(i, j)) not in (main, source, dest):
                return
    if width - x > 850 and height - y > 570:
        image = ImageGrab.grab(bbox=(x, y, width, height))
        if any(hi - lo > 80 for lo, hi in image.getextrema()):
            image.save(out / "workspace.png")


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
    first.shell_output = b"test@frankfurt:~$ ls -lh\r\nassets/  configs/  docs/  releases/  backup.tar.gz\r\ntest@frankfurt:~$ "
    second.shell_output = b"test@backup:~$ ls\r\narchive/  docs/  logs/  snapshots/\r\ntest@backup:~$ "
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
            dragged = exercise_drag(source, dest)
            print("Native drag dispatched:", dragged)
            if dragged:
                capture(dest).save(out / "drag-result.png")
                # Cancel the preview to exercise the keyboard-free clipboard path too.
                click(dest, 502, 453)
            click(source, 84, 154 + 5 * 35)
            image = capture(source)
            click(source, image.width - 160, image.height - 26)
            image = capture(dest)
            click(dest, image.width - 56, image.height - 26)
            time.sleep(0.4)
            capture(dest).save(out / "copy-route.png")
            click(dest, 120, image.height - 41)  # Direct mode, then choose PC for the fixture.
            time.sleep(0.3)
            capture(dest).save(out / "copy-direct.png")
            both_windows(main, source, dest, out)
            image = capture(dest)
            click(dest, 196, image.height - 41)
            click(dest, image.width - 72, image.height - 41)
            time.sleep(2)
            capture(dest).save(out / "copy-done.png")
            wait_for(lambda: (b / "backup.tar.gz").is_file(), "Missing transfer", 12)
            assert (b / "backup.tar.gz").read_bytes() == (a / "backup.tar.gz").read_bytes()
            assert len(first.shells) == len(second.shells) == 1
            assert not any(b.glob(".nexssh-*.part"))
            if dragged:
                # Preview should contain the same green confirmation button.
                from PIL import Image
                with Image.open(out / "drag-result.png") as preview:
                    red, green, _ = preview.getpixel((575, 443))
                    assert green > red + 20, "Drag did not produce a transfer preview"
            frame_controls(dest)
            assert user.IsWindow(source) and user.IsWindow(main)
            user.PostMessageW(source, 0x10, 0, 0)
            wait_for(lambda: not windows(main), "Detached windows did not close")
    finally:
        first.close()
        second.close()


if __name__ == "__main__":
    output = Path(sys.argv[2])
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        run(Path(sys.argv[1]).resolve(), output, Path(tmp))
