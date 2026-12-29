"""Open a detached read-only bucket against a loopback ListObjectsV2 endpoint."""
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import sys
import tempfile
from threading import Event, Thread
import time

from detached import check_caption_icons, check_corners, windows
from profile_ui import client
from visual import capture, click, profile, user, wait_for


class Bucket(BaseHTTPRequestHandler):
    requested = Event()

    def do_GET(self):
        objects = "".join(
            f"<Contents><Key>{name}</Key><LastModified>2026-12-28T12:20:00Z</LastModified>"
            f"<ETag>test</ETag><Size>{size}</Size><StorageClass>STANDARD</StorageClass></Contents>"
            for name, size in [("index.html", 2503), ("manifest.json", 4400),
                               ("nexssh-win64.zip", 42600000), ("release.txt", 851)])
        folders = "".join(f"<CommonPrefixes><Prefix>{name}/</Prefix></CommonPrefixes>"
                          for name in ("assets", "backups", "releases"))
        data = (f'<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">'
                f"<Name>builds</Name><IsTruncated>false</IsTruncated>"
                f"{objects}{folders}</ListBucketResult>").encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/xml")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        self.requested.set()


def run(binary, out, temp, port):
    path = temp / "s3-profile"
    profile(path, None, "settings")
    settings = path / "settings.json"
    cfg = json.loads(settings.read_text())
    cfg.update(theme="light", sidebarAutoHide=False)
    settings.write_text(json.dumps(cfg))
    bucket = dict(id="fixture", name="Build Storage", bucket="builds", region="us-east-1",
                  endpoint=f"http://127.0.0.1:{port}", prefix="", virtual_host=False,
                  public=True, readonly=True, http=True)
    (path / "s3.json").write_text(json.dumps([bucket]))
    with client(binary, path) as main:
        capture(main).save(out / "s3-home.png")
        click(main, 319, 274)
        assert Bucket.requested.wait(7), "S3 list not requested"
        time.sleep(1)
        image = capture(main)
        image.save(out / "s3-tab.png")
        click(main, image.width - 73, 72)
        hwnd = wait_for(lambda: windows(main), "Detached S3 window not found")[0]
        time.sleep(1)
        image = capture(hwnd)
        image.save(out / "s3-browser.png")
        check_caption_icons(image)
        check_corners(hwnd)
        click(hwnd, image.width - 195, 23)
        wait_for(lambda: not windows(main), "Could not dock bucket")


if __name__ == "__main__":
    dest = Path(sys.argv[2])
    dest.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp, ThreadingHTTPServer(("127.0.0.1", 0), Bucket) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            run(Path(sys.argv[1]).resolve(), dest, Path(temp), server.server_port)
        finally:
            server.shutdown()
