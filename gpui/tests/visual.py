"""Capture the same isolated screens and dialog sections with the Slint inspector and GPUI on Windows."""
import argparse
import ctypes as c
from ctypes import wintypes as wt
from io import BytesIO
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time
from PIL import Image, ImageChops, ImageStat

from loopback import ROOT, user, window, payload, wait_for
from terminal_fonts_ui import Inspector, screenshot
from metrics_ui import Fixture


def capture(hwnd):
    g = c.windll.gdi32
    r = wt.RECT()
    user.GetClientRect(hwnd, c.byref(r))
    w, h = r.right, r.bottom
    for func in [user.GetDC, g.CreateCompatibleDC, g.CreateCompatibleBitmap, g.SelectObject]:
        func.restype = c.c_void_p
    dc = c.c_void_p(user.GetDC(hwnd))
    mem = c.c_void_p(g.CreateCompatibleDC(dc))
    bmp = c.c_void_p(g.CreateCompatibleBitmap(dc, w, h))
    orig = c.c_void_p(g.SelectObject(mem, bmp))
    try:
        assert user.PrintWindow(hwnd, mem, 3)
        g.SelectObject(mem, orig)
        pixels = c.create_string_buffer(w * h * 4)
        header = (c.c_int * 10)(40, w, -h, 0x200001, 0, 0, 0, 0, 0, 0)
        assert g.GetDIBits(mem, bmp, 0, h, pixels, header, 0)
        return Image.frombytes("RGB", (w, h), pixels.raw, "raw", "BGRX")
    finally:
        g.DeleteObject(bmp)
        g.DeleteDC(mem)
        user.ReleaseDC(hwnd, dc)


PANELS = {
    "interface": ("settings", "Интерфейс", 225),
    "terminal": ("settings", "Терминал", 385),
    "files": ("settings", "Файлы", 423),
    "keyboard": ("settings", "Клавиатура", 300),
    "agents": ("settings", "ИИ-агенты", 460),
    "backup": ("settings", "Резервная копия", 547),
    "about": ("settings", "О программе", 585),
    "login": ("editor", "Вход", 428),
    "connection": ("editor", "Подключение", 506),
    "ports": ("editor", "Порты", 590),
    "commands": ("editor", "Команды", 668),
    "access": ("editor", "ИИ-агенты", 750),
}


def click(hwnd, x, y):
    for msg, flag in [(512, 0), (513, 1), (514, 0)]:
        user.PostMessageW(hwnd, msg, flag, (y << 16) | x)
        time.sleep(0.06)
    time.sleep(0.32)


def gpui(binary, path, screen):
    screen, tab, x = PANELS.get(screen, (screen, None, None))
    args = ["--connect", "fixture"] if screen == "term" else []
    proc = subprocess.Popen([binary] + args, env=dict(os.environ, NEXSSH_DATA_DIR=str(path)))
    try:
        def ready():
            if proc.poll() is not None:
                raise RuntimeError(f"GPUI exited with {proc.returncode} before capture")
            handle = window(proc)
            bounds = wt.RECT()
            if handle and user.GetClientRect(handle, c.byref(bounds)) and (bounds.right, bounds.bottom) == (1180, 760):
                return handle
            return None

        hwnd = wait_for(ready, "Expected a GPUI client area of 1180 × 760")
        time.sleep(0.65)
        if screen in ("settings", "editor", "quick"):
            y = dict(settings=190, editor=734, quick=127)[screen]
            click(hwnd, 97, y)
            if tab:
                if screen == "settings":
                    click(hwnd, 100, x)
                else:
                    click(hwnd, x, 155)
                user.PostMessageW(hwnd, 512, 0, (60 << 16) | 100)
                time.sleep(0.20)
        assert ready() == hwnd, "GPUI window changed during capture"
        shot = capture(hwnd)
        if tab and screen == "settings":
            assert sum(shot.getpixel((205, x))) > sum(shot.getpixel((205, 186))), tab
        elif tab:
            assert sum(shot.getpixel((x, 145))) < sum(shot.getpixel((354, 145))), tab
        return shot
    finally:
        handle = window(proc)
        if handle:
            user.PostMessageW(handle, 0x10, 0, 0)
        try:
            proc.wait(4)
        except subprocess.TimeoutExpired:
            proc.terminate()
            proc.wait()


def slint(binary, path, screen):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = dict(os.environ, NEXSSH_DATA_DIR=str(path), SLINT_MCP_PORT=str(port), SLINT_BACKEND="headless")
    proc = subprocess.Popen([binary], env=env, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        ui = Inspector(port)
        screen, tab, _ = PANELS.get(screen, (screen, None, None))
        label = dict(settings="Настройки", editor="Добавить сервер", quick="Подключиться",
                     term="Font fixture").get(screen)
        if label:
            ui.press(label)
            if tab:
                ui.press(tab, "Tab")
        time.sleep(0.65)
        return Image.open(BytesIO(screenshot(ui))).convert("RGB")
    finally:
        proc.terminate()
        proc.wait()


def profile(path, fixture, screen):
    path.mkdir()
    settings = dict(language="ru", theme="black", autoUpdateCheck=False, agentsEnabled=False,
                    explorerMenu=False, closeAction="quit", restoreTabs="never", fontSize=13,
                    lineHeight=1.25, highlightKeywords=False, filesOpen=False)
    (path / "settings.json").write_text(json.dumps(settings))
    if screen in ("saved", "term"):
        servers = [dict(id="fixture", name="Font fixture", host="127.0.0.1",
                        port=fixture.port, user="first", auth="auto"),
                   dict(id="demo", name="Testing", host="example.test", user="danil", group="Dev")]
        (path / "servers.json").write_text(json.dumps(dict(version=1, servers=servers, groups=["Dev"])))
        (path / "known_hosts").write_text(
            f"[127.0.0.1]:{fixture.port} {fixture.key.get_name()} {fixture.key.get_base64()}\n")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--slint", type=Path, default=ROOT / "target/debug/nexssh-slint.exe")
    parser.add_argument("--gpui", type=Path, default=ROOT / "gpui/target/release/nexssh-gpui.exe")
    parser.add_argument("--out", type=Path, default=ROOT / "target/gpui-comparison")
    parser.add_argument("--screens", nargs="+", default=["home", "saved", "term", "settings", "editor", "quick", *PANELS])
    args = parser.parse_args()
    args.out.mkdir(exist_ok=True, parents=True)
    shutil.copyfile(Path(__file__).with_name("compare.html"), args.out / "index.html")
    fixture = Fixture(payload())
    try:
        for screen in args.screens:
            with tempfile.TemporaryDirectory() as d:
                images = []
                for renderer, binary in [(slint, args.slint), (gpui, args.gpui)]:
                    path = Path(d) / renderer.__name__
                    profile(path, fixture, screen)
                    shot = renderer(binary.resolve(), path, screen)
                    shot.save(args.out / f"{screen}-{renderer.__name__}.png")
                    images.append(shot)
                assert images[0].size == images[1].size, [im.size for im in images]
                difference = ImageChops.difference(*images)
                changed = sum(difference.convert("L").histogram()[21:])
                average = sum(ImageStat.Stat(difference).mean) / 3
                print(f"{screen}: mean absolute channel error {average:.3f}/255, pixels above 20 gray levels {changed}")
    finally:
        fixture.close()


if __name__ == "__main__":
    main()
