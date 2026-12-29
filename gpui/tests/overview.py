"""Capture the native GPUI overview with disposable loopback SSH connections."""
import json
import sys
import tempfile
import time
from pathlib import Path

from profile_ui import client
from visual import Fixture, capture, click, profile, wait_for


def metrics(user, number):
    """Monotonic Linux counters with independent load patterns per connection."""
    load, ram, used, days, rx, tx = {
        "first": ([23, 18, 31, 24, 43, 25, 20, 32, 30, 52, 42, 24, 18, 27, 25], 3, 23, 28, 12, 3),
        "second": ([68, 73, 55, 82, 60, 64, 49, 57, 75, 85, 61, 78, 64, 72, 86], 6, 38, 9, 28, 56),
        "db": ([29, 39, 62, 51, 38, 58, 66, 36, 47, 29, 57, 48, 39, 33, 41], 7, 59, 45, 6, 4),
        "dev": ([12, 7, 11, 9, 14, 18, 13, 28, 11, 8, 7, 14, 8, 11, 9], 2, 14, 2, 2, 1),
    }[user]
    busy = sum(load[i % len(load)] for i in range(number))
    return (f"@stat\ncpu {busy} 0 0 {number * 100 - busy} 0 0 0 0\n"
            f"@mem\nMemTotal: 8388608 kB\nMemAvailable: {(8 - ram) * 1048576} kB\n"
            f"@uptime\n{days * 86400 + ram * 3600 + number * 4}.0 0\n"
            f"@net\neth0: {rx * 500000 * number} 0 0 0 0 0 0 0 {tx * 500000 * number}\n"
            f"@df\nFilesystem 1024-blocks Used Available Capacity Mounted-on\n"
            f"/dev/test 67108864 {used * 1048576} {(64 - used) * 1048576} {used * 100 // 64}% /\n").encode()


def run(binary, out, view, theme):
    fixture = Fixture(metrics=metrics)
    try:
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "profile"
            profile(path, None, "settings")
            settings = path / "settings.json"
            cfg = json.loads(settings.read_text())
            cfg.update(theme=theme, sidebarAutoHide=False, compactNavigation=False,
                       statusBar=True, overviewView=view)
            settings.write_text(json.dumps(cfg))
            names = ["Frankfurt VPS", "API Gateway", "PostgreSQL", "Docker Dev"]
            users = ["first", "second", "db", "dev"]
            servers = [dict(id=u, name=n, host="127.0.0.1", user=u,
                            port=fixture.port, auth="auto") for u, n in zip(users, names)]
            (path / "servers.json").write_text(json.dumps(dict(version=1, servers=servers)))
            (path / "known_hosts").write_text(
                f"[127.0.0.1]:{fixture.port} {fixture.key.get_name()} {fixture.key.get_base64()}\n")
            args = [item for u in users for item in ("--connect", u)]
            with client(binary, path, *args) as hwnd:
                wait_for(lambda: len(fixture.shells) == len(users), "Missing test tabs", 20)
                click(hwnd, 88, 97)  # Servers
                samples = 16 if view == "cards" else 3
                wait_for(lambda: all(fixture.count(u) >= samples for u in users),
                         "Not all sessions are monitored", 85)
                click(hwnd, 435, 221)  # Check TCP on loopback only
                time.sleep(0.6)
                image = capture(hwnd)
                assert any(hi - lo > 50 for lo, hi in image.getextrema()), "Empty capture"
                image.save(out / f"overview-{view}.png")
                assert len(fixture.shells) == len(users), "Unexpected SSH sign-in"
    finally:
        fixture.close()


if __name__ == "__main__":
    destination = Path(sys.argv[2])
    destination.mkdir(parents=True, exist_ok=True)
    for mode, palette in [("cards", "black"), ("table", "light")]:
        run(Path(sys.argv[1]).resolve(), destination, mode, palette)
