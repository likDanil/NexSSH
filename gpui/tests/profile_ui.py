"""Check preferences and suspended SSH tabs with a disposable GPUI profile."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

from visual import PANELS, ROOT, c, wt, Fixture, click, payload, profile, user, wait_for, window


def section(hwnd, name):
    click(hwnd, 100, PANELS[name][2])


@contextmanager
def client(binary, folder, *args):
    proc = subprocess.Popen([binary, *args], env=dict(os.environ, NEXSSH_DATA_DIR=str(folder)))
    try:
        handle = wait_for(lambda: window(proc), "GPUI window not found")
        time.sleep(0.8)
        yield handle
        if user.IsWindow(handle) and proc.poll() is None:
            user.PostMessageW(handle, 0x10, 0, 0)
        assert proc.wait(6) == 0
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait()


def window_controls(binary, path):
    from visual import capture

    profile(path, None, "settings")
    for settings_open in (False, True):
        with client(binary, path) as hwnd:
            def press(right_offset):
                bounds = wt.RECT()
                assert user.GetClientRect(hwnd, c.byref(bounds))
                click(hwnd, bounds.right - right_offset, 20)

            if settings_open:
                click(hwnd, 97, 190)
            # Check all non-client resize zones and native caption dragging.
            for x, y, expected in [(1, 1, 13), (500, 1, 12), (1178, 1, 14),
                                   (1, 300, 10), (1178, 300, 11),
                                   (1, 758, 16), (500, 758, 15), (1178, 758, 17),
                                   (24, 19, 2)]:
                point = wt.POINT(x, y)
                assert user.ClientToScreen(hwnd, c.byref(point))
                user.PostMessageW(hwnd, 512, 0, (y << 16) | x)
                pos = (point.y << 16) | (point.x & 65535)
                wait_for(lambda: user.SendMessageW(hwnd, 132, 0, pos) == expected,
                         f"Missing Windows hit target at {x}, {y}")
            press(69)
            wait_for(lambda: user.IsZoomed(hwnd), "Could not maximize window")
            press(69)
            wait_for(lambda: not user.IsZoomed(hwnd), "Could not restore window")
            press(115)
            wait_for(lambda: user.IsIconic(hwnd), "Could not minimize window")
            user.ShowWindow(hwnd, 9)  # SW_RESTORE
            wait_for(lambda: not user.IsIconic(hwnd), "Could not restore minimized window")

            def close_hovered():
                # ShowWindow may return before the restored title bar has been laid out.
                bounds = wt.RECT()
                user.GetClientRect(hwnd, c.byref(bounds))
                if bounds.right < 600 or bounds.bottom < 100:
                    return False
                user.PostMessageW(hwnd, 512, 0, (20 << 16) | (bounds.right - 23))
                time.sleep(0.10)
                image = capture(hwnd)
                red, green, _ = image.getpixel((image.width - 35, 12))
                return red > 150 and green < 90

            wait_for(close_hovered, "Close button not ready after restore")
            press(23)
            wait_for(lambda: not user.IsWindow(hwnd), "Close button did not exit")


def commands_panel(binary, path):
    from visual import capture

    path.mkdir()
    with client(binary, path, "--smoke", "--smoke-commands") as hwnd:
        def grip(y):
            image = capture(hwnd)
            return (image.getpixel((710, y)) != image.getpixel((675, y))
                    and image.getpixel((710, y)) == image.getpixel((700, y)))

        wait_for(lambda: grip(510), "Missing AI command panel")
        for msg, y, flag in [(512, 510, 0), (513, 510, 1), (512, 472, 1),
                             (512, 405, 1), (514, 405, 0)]:
            user.PostMessageW(hwnd, msg, flag, (y << 16) | 706)
            time.sleep(0.10)
        user.PostMessageW(hwnd, 512, 0, (250 << 16) | 706)
        wait_for(lambda: grip(405), "Panel failed to grow")
        click(hwnd, 310, 423)
        assert grip(701)
        click(hwnd, 314, 718)
        assert grip(405)
        click(hwnd, 1154, 423)
        assert not grip(405) and not grip(701)
        click(hwnd, 1018, 20)
        click(hwnd, 925, 201)
        wait_for(lambda: grip(405), "Reopening the panel lost its height")


def settings(binary, path):
    profile(path, None, "settings")
    with client(binary, path) as hwnd:
        click(hwnd, 97, 190)
        section(hwnd, "terminal")
        click(hwnd, 914, 214)
        click(hwnd, 1069, 270)
        click(hwnd, 1069, 442)
        section(hwnd, "files")
        click(hwnd, 998, 255)
        click(hwnd, 910, 366)
        click(hwnd, 1018, 422)
        click(hwnd, 1069, 478)
        click(hwnd, 420, 645)
        for letter in "txt, log":
            user.PostMessageW(hwnd, 0x102, ord(letter), 1)
            time.sleep(0.025)
        click(hwnd, 1030, 645)
    prefs = path / "gpui-settings.json"
    values = json.loads(prefs.read_text(encoding="utf-8"))["options"]
    assert values["cursorStyle"] == "block"
    assert values["cursorBlink"] and values["copyOnSelect"]
    assert values["filesDoubleClick"] == "edit" and values["filesShowHidden"]
    assert values["filesSort"] == "size" and values["filesSortDesc"]
    assert values["editorAssociations"][0]["extensions"] == ["log", "txt"]
    assert "gpuAcceleration" not in values
    with client(binary, path):
        pass
    assert json.loads(prefs.read_text(encoding="utf-8"))["options"] == values


def pickers(binary, path):
    profile(path, None, "settings")
    f = path / "settings.json"
    cfg = json.loads(f.read_text())
    cfg.update(highlightKeywords=True, agentsEnabled=True,
               editorAssociations=[dict(extensions=["txt"], editor="system", command="")])
    f.write_text(json.dumps(cfg))
    with client(binary, path) as hwnd:
        click(hwnd, 97, 190)
        click(hwnd, 1010, 562)
        click(hwnd, 1010, 459)
        section(hwnd, "files")
        click(hwnd, 930, 588)
        # Select Other regardless of which programs are installed.
        for key in (0x23, 0x0D):
            user.PostMessageW(hwnd, 0x100, key, 1)
            user.PostMessageW(hwnd, 0x101, key, 0xC0000001)
            time.sleep(0.12)
        section(hwnd, "terminal")
        point = wt.POINT(560, 410)
        assert user.ClientToScreen(hwnd, c.byref(point))
        user.PostMessageW(hwnd, 0x200, 0, (410 << 16) | 560)
        user.PostMessageW(hwnd, 0x20A, (-2400 & 0xFFFF) << 16, (point.y << 16) | (point.x & 0xFFFF))
        time.sleep(0.4)
        click(hwnd, 549, 457)
        click(hwnd, 386, 360)
        click(hwnd, 800, 306)
    opts = json.loads((path / "gpui-settings.json").read_text(encoding="utf-8"))["options"]
    assert abs(opts["lineHeight"] - 1.3) < 1e-5
    assert opts["editorAssociations"][0]["editor"] == "custom"
    assert opts["highlightColors"]["error"] == "#ffca00"
    assert not opts["agentsEnabled"]  # Imported preferences require a fresh GPUI opt-in.


def navigation(binary, path, output):
    from ssh_fixture import Server
    from visual import capture
    home = path.parent / "remote/home/test"
    (home / "docs").mkdir(parents=True)
    (home / "readme.txt").write_text("test")
    fixture = Server(path.parent / "remote")
    fixture.shell_output = payload()
    output.mkdir(exist_ok=True, parents=True)
    try:
        profile(path, fixture, "saved")
        servers = path / "servers.json"
        data = json.loads(servers.read_text())
        data["servers"][1].update(host="127.0.0.1", port=fixture.port, user="second")
        servers.write_text(json.dumps(data))
        f = path / "settings.json"
        cfg = json.loads(f.read_text())
        cfg.update(filesOpen=True, filesWidth=324, connectionClick="double")
        f.write_text(json.dumps(cfg))
        with client(binary, path) as hwnd:
            def shot(name):
                user.PostMessageW(hwnd, 512, 0, (60 << 16) | 100)
                time.sleep(0.20)
                image = capture(hwnd)
                image.save(output / (name + ".png"))
                return image

            def key(code):
                user.PostMessageW(hwnd, 0x100, code, 1)
                user.PostMessageW(hwnd, 0x101, code, 0xC0000001)
                time.sleep(0.18)

            click(hwnd, 282, 20)
            shot("newtabs")
            click(hwnd, 345, 64)
            expanded = shot("groupsearch")
            click(hwnd, 326, 163)
            folded = shot("folded")
            assert expanded.getpixel((850, 200)) != folded.getpixel((850, 200))
            click(hwnd, 900, 570)
            click(hwnd, 217, 159)
            menu = shot("shellchoose")
            # Find the separator above the settings row for any shell count.
            y = next(y for y in range(120, 650) if menu.getpixel((29, y)) == (28, 30, 33))
            click(hwnd, 94, y + 20)
            settings_screen = shot("shellcfg")
            assert sum(settings_screen.getpixel((205, PANELS["terminal"][2]))) > sum(settings_screen.getpixel((205, 186)))
            key(27)
            click(hwnd, 97, 128)
            # Only the ungrouped fixture is visible after collapsing Dev.
            key(13)
            wait_for(lambda: fixture.shells, "Quick Connect failed to open the local fixture", 8)
            time.sleep(1)
            shot("sftp")
            click(hwnd, 933, 155)
            key(0x28)
            selected = shot("sftp-selected")
            assert selected.getpixel((1090, 180)) != selected.getpixel((1090, 155))
            for msg, flag in [(512, 0), (516, 2), (517, 0)]:
                user.PostMessageW(hwnd, msg, flag, (183 << 16) | 940)
                time.sleep(.06)
            context = shot("sftp-menu")
            assert context.getpixel((1080, 242)) != selected.getpixel((1080, 242))
            key(27)
    finally:
        fixture.close()


def activity(binary, path):
    from visual import capture

    fixture = Fixture(b"Do you want to continue? [Y/n] ")
    try:
        profile(path, fixture, "saved")
        with client(binary, path, "--connect", "fixture") as hwnd:
            wait_for(lambda: fixture.shells, "Missing terminal", 8)

            def notified():
                r, g, b = capture(hwnd).getpixel((192, 11))
                return r > 150 and r > g > b

            wait_for(notified, "Missing amber notification counter", 6)
            click(hwnd, 180, 19)
            click(hwnd, 500, 74)

            def check_notifications():
                def selected():
                    image = capture(hwnd)
                    return (image.width > 205 and image.height > 262
                            and sum(image.getpixel((205, PANELS["notifications"][2]))) > sum(image.getpixel((205, 186))))

                wait_for(selected, "Notification preferences tab did not open", 4)

            check_notifications()
            section(hwnd, "interface")
            click(hwnd, 1020, 190)
            check_notifications()
            section(hwnd, "agents")
            click(hwnd, 985, 255)
            check_notifications()
            section(hwnd, "terminal")
            section(hwnd, "notifications")
            check_notifications()
            click(hwnd, 990, 462)
            click(hwnd, 772, 177)  # Duplicate the first built-in and discard the draft.
            click(hwnd, 706, 565)
            click(hwnd, 783, 665)
            for y, text in [(266, "Demo"), (376, "Hello"), (496, "Hello world")]:
                click(hwnd, 490, y)
                for letter in text:
                    user.PostMessageW(hwnd, 0x102, ord(letter), 1)
                    time.sleep(0.025)
            click(hwnd, 838, 496)
            click(hwnd, 820, 578)
        prefs = path / "gpui-settings.json"
        options = json.loads(prefs.read_text(encoding="utf-8"))["options"]
        config = options["activityCenter"]
        assert len(config["global"]["rules"]) == 1
        assert config["global"]["rules"][0]["pattern"] == "Hello"
        assert "Hello world" not in json.dumps(config)
        assert "Do you want to continue?" not in json.dumps(config)
        with client(binary, path):
            pass
        assert json.loads(prefs.read_text(encoding="utf-8"))["options"]["activityCenter"] == config
    finally:
        fixture.close()


def restore(binary, path, *, manual):
    fixture = Fixture(payload())
    try:
        profile(path, fixture, "saved")
        f = path / "settings.json"
        cfg = json.loads(f.read_text())
        tab = dict(title="fixture", kind="ssh", target={"serverId": "fixture"})
        cfg.update(restoreTabs="always", lastTabs={"active": 0, "tabs": [tab]})
        if manual:
            cfg["connectionRules"] = {"startup": "manual"}
        f.write_text(json.dumps(cfg))
        with client(binary, path) as hwnd:
            if manual:
                assert not fixture.shells
                user.PostMessageW(hwnd, 0x100, 13, 0x1C0001)
                user.PostMessageW(hwnd, 0x101, 13, 0xC01C0001)
            wait_for(lambda: fixture.shells, "SSH tab did not reconnect", 6)
            assert len(fixture.shells) == 1
        saved = json.loads((path / "gpui-settings.json").read_text(encoding="utf-8"))["options"]["lastTabs"]
        assert len(saved["tabs"]) == 1
        assert saved["tabs"][0]["target"]["serverId"] == "fixture"
    finally:
        fixture.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--gpui", type=Path, default=ROOT / "gpui/target/release/nexssh-gpui.exe")
    binary = parser.parse_args().gpui.resolve()
    with tempfile.TemporaryDirectory() as d:
        window_controls(binary, Path(d) / "caption")
        commands_panel(binary, Path(d) / "commands")
        settings(binary, Path(d) / "settings")
        pickers(binary, Path(d) / "pickers")
        navigation(binary, Path(d) / "navigation", ROOT / "target/nav")
        activity(binary, Path(d) / "activity")
        restore(binary, Path(d) / "manual", manual=True)
        restore(binary, Path(d) / "automatic", manual=False)
    print("GPUI preference persistence and SSH restoration OK")
