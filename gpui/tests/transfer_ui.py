"""Run the Windows OLE roundtrip against a temporary loopback SFTP server."""
from pathlib import Path
import json
import os
import subprocess
import sys
import tempfile
import time

from visual import capture, profile, user, wait_for, window
from ssh_fixture import Server


def run(binary):
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        remote = base / "remote"
        home = remote / "home/test"
        (home / "docs").mkdir(parents=True)
        local = base / "transfer.txt"
        local.write_bytes(bytes(range(256)) * 8193)
        dest = base / "out"
        dest.mkdir()
        fixture = Server(remote)
        try:
            path = base / "profile"
            profile(path, fixture, "saved")
            f = path / "settings.json"
            cfg = json.loads(f.read_text())
            cfg.update(filesOpen=True, sidebarAutoHide=False)
            f.write_text(json.dumps(cfg))
            env = dict(os.environ, NEXSSH_DATA_DIR=str(path), NEXSSH_DRAG_FROM=str(local),
                       NEXSSH_DRAG_INTO=str(dest))
            proc = subprocess.Popen([binary, "--ignored", "explorer_roundtrip", "--nocapture"], env=env)
            try:
                h = wait_for(lambda: window(proc), "Window not found")
                wait_for(lambda: fixture.shells, "No test session")
                time.sleep(1.3)
                user.PostMessageW(h, 0x8053, 0, 0)
                uploaded = home / local.name
                def same(file):
                    return file.exists() and file.read_bytes() == local.read_bytes()
                wait_for(lambda: same(uploaded), "Upload failed", 9)
                # Wait until the refreshed file name has actually painted after the upload.
                def row_visible():
                    region = capture(h).convert("L").crop((832, 199, 898, 217))
                    return region.getextrema()[1] - region.getextrema()[0] > 70
                wait_for(row_visible, "File row did not appear", 6)
                for msg, x, flag in [(512, 889, 0), (513, 889, 1), (512, 910, 1), (514, 910, 0)]:
                    user.PostMessageW(h, msg, flag, (211 << 16) | x)
                    time.sleep(.13)
                wait_for(lambda: same(dest / local.name), "Export failed", 10)
                user.PostMessageW(h, 0x10, 0, 0)
                assert proc.wait(5) == 0
                print("Explorer -> SFTP -> Explorer OK")
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait()
        finally:
            fixture.close()


if __name__ == "__main__":
    run(Path(sys.argv[1]))
