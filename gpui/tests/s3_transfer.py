"""Exercise GPUI with native Windows Shell data objects and loopback S3."""
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import time

from visual import capture, profile, user, wait_for, window
from s3_loopback import fixture


def run(binary, folder):
    with fixture() as (api, _, port), tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        local = base / ("folder/docs/transfer.txt" if folder else "transfer.txt")
        local.parent.mkdir(parents=True, exist_ok=True)
        data = bytes(range(256)) * 8193
        local.write_bytes(data)
        dest = base / "out"
        dest.mkdir()
        path = base / "profile"
        profile(path, None, "settings")
        key = local.relative_to(base).as_posix()
        env = dict(os.environ, NEXSSH_DATA_DIR=str(path), NEXSSH_S3_TEST_PORT=str(port),
                   NEXSSH_DRAG_FROM=str(base / ("folder" if folder else local.name)),
                   NEXSSH_DRAG_INTO=str(dest))
        proc = subprocess.Popen([binary, "--ignored", "explorer_roundtrip", "--nocapture"], env=env)
        try:
            h = wait_for(lambda: window(proc), "Window not found")
            time.sleep(1.5)
            user.PostMessageW(h, 0x8053, 0, 0)
            wait_for(lambda: api.list_objects_v2(Bucket="test-bucket", Prefix=key)["KeyCount"],
                     "Upload failed", 9)
            assert api.get_object(Bucket="test-bucket", Key=key)["Body"].read() == data
            time.sleep(.8)
            for msg, x, flag in [(512, 310, 0), (513, 310, 1), (512, 345, 1), (514, 345, 0)]:
                user.PostMessageW(h, msg, flag, (148 << 16) | x)
                time.sleep(.13)
            file = dest / key
            wait_for(lambda: file.exists() and file.read_bytes() == data, "Export failed", 10)
            user.PostMessageW(h, 0x10, 0, 0)
            assert proc.wait(5) == 0
            print("Explorer -> S3 -> Explorer OK", key)
        except Exception:
            if proc.poll() is None:
                capture(h).save("target/s3-drag-failure.png")
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait()


if __name__ == "__main__":
    for directory in (False, True):
        run(Path(sys.argv[1]), directory)
