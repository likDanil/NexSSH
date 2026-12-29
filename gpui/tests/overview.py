"""Capture the native GPUI overview with disposable loopback SSH connections."""
import json
import sys
import tempfile
import time
from pathlib import Path

from profile_ui import client
from visual import Fixture, capture, click, profile, wait_for


def run(binary, out, view, theme):
    fixture = Fixture()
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
                wait_for(lambda: all(fixture.count(u) >= 3 for u in users),
                         "Not all sessions are monitored", 24)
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
