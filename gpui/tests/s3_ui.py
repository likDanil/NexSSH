"""Verify the S3 UI with a disposable profile, local Moto and a test-only file association."""
import json
from pathlib import Path
import sys
import tempfile
import time

from profile_ui import client
from s3_loopback import fixture
from visual import ROOT, click, profile, user, wait_for


def type_text(hwnd, value):
    for char in value:
        user.PostMessageW(hwnd, 0x102, ord(char), 1)
        time.sleep(0.025)


def run():
    with fixture() as (api, endpoint, _), tempfile.TemporaryDirectory() as tmp:
        bucket = "test-bucket"
        data = b"Hello S3!\nNexSSH preview"
        api.put_object(Bucket=bucket, Key="example.txt", Body=data, ACL="public-read")
        api.put_object(Bucket=bucket, Key="logs/access.log", Body=data, ACL="public-read")
        api.put_bucket_acl(Bucket=bucket, ACL="public-read")
        path = Path(tmp) / "profile"
        profile(path, None, "settings")
        editor = path / "test_editor.py"
        editor.write_text(
            "from pathlib import Path\nimport sys\n"
            "Path(__file__).with_suffix('.result').write_bytes(Path(sys.argv[1]).read_bytes())"
        )
        f = path / "settings.json"
        cfg = json.loads(f.read_text())
        cfg.update(
            connectionClick="single", sidebarAutoHide=False, restoreTabs="always",
            editorAssociations=[dict(extensions=["txt"], editor="custom",
                                     command=f'"{sys.executable}" "{editor}" "{{file}}"')],
        )
        f.write_text(json.dumps(cfg))
        ssh = dict(id="ssh", name="SSH demo", host="example.test", user="demo", group="Dev")
        (path / "servers.json").write_text(json.dumps(dict(version=1, groups=["Dev"], servers=[ssh])))
        app = ROOT / "gpui/target/release/nexssh-gpui.exe"
        with client(app, path) as h:
            # Move up across the gap between the footer button and the S3 item.
            for y in (736, 715, 695):
                user.PostMessageW(h, 512, 0, (y << 16) | 74)
                time.sleep(.15)
            click(h, 74, 695)
            type_text(h, "Data")
            click(h, 651, 324)
            type_text(h, endpoint)
            click(h, 860, 391)
            click(h, 652, 428)  # Existing SSH group
            click(h, 415, 523)
            click(h, 850, 624)  # HTTP for local fixture
            click(h, 850, 559)  # Anonymous
            click(h, 823, 603)
            wait_for(lambda: (path / "s3.json").exists(), "Profile was not saved", 5)
            saved = json.loads((path / "s3.json").read_text(encoding="utf-8"))[0]
            assert saved["bucket"] == ""
            assert saved["group"] == "Dev" and saved["public"] and saved["http"]
            click(h, 81, 271)
            time.sleep(0.5)
            click(h, 316, 148)  # Choose test-bucket in the service listing
            click(h, 1067, 185)
            result = editor.with_suffix(".result")
            wait_for(result.exists, "The .txt association was not invoked", 6)
            assert result.read_bytes() == data
            click(h, 321, 148)
            click(h, 86, 158)  # Local shell
            click(h, 280, 21)  # Back to S3
        state = json.loads((path / "gpui-settings.json").read_text(encoding="utf-8"))
        tabs = state["options"]["lastTabs"]
        assert [t["kind"] for t in tabs["tabs"]] == ["s3", "local"]
        assert tabs["active"] == 0
        assert tabs["tabs"][0]["target"]["bucketId"] == saved["id"]
        with client(app, path) as h:
            user.PostMessageW(h, 0x100, 13, 0x1C0001)
            user.PostMessageW(h, 0x101, 13, 0xC01C0001)
            time.sleep(1)
            result.unlink()
            click(h, 316, 148)  # Choose test-bucket in the service listing
            click(h, 1067, 185)
            wait_for(result.exists, "Restored S3 tab did not reconnect", 6)
            assert result.read_bytes() == data
        print("S3 hover menu, bucket discovery, groups, file associations and tab restoration OK")


if __name__ == "__main__":
    run()
