"""Windows regression for concurrent GUI launches, tray restore and Explorer."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from loopback import mark_release_seen, user, window
from ssh_fixture import wait_for


def sign_in(binary):
    """Exercise the same launch flag as Windows without changing the user's Run key."""
    for mode in ("normal", "minimized", "tray"):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            mark_release_seen(folder)
            (folder / "gpui-settings.json").write_text(json.dumps({"options": {
                "startupMode": mode, "autoUpdateCheck": False,
                "closeAction": "quit", "restoreTabs": "never",
            }}))
            env = dict(os.environ, NEXSSH_DATA_DIR=tmp)
            proc = subprocess.Popen([binary, "--autostart"], env=env)
            try:
                hwnd = wait_for(lambda: window(proc, include_hidden=True), "No main window")
                def expected():
                    if mode == "tray":
                        return not user.IsWindowVisible(hwnd)
                    return user.IsWindowVisible(hwnd) and bool(user.IsIconic(hwnd)) == (mode == "minimized")

                wait_for(expected, f"Unexpected window state for {mode}")
                subprocess.run([binary, "--autostart"], env=env, check=True, timeout=18)
                time.sleep(0.4)
                assert proc.poll() is None and expected(), f"Repeated sign-in changed {mode}"
                subprocess.run([binary], env=env, check=True, timeout=18)
                wait_for(lambda: window(proc) == hwnd and not user.IsIconic(hwnd),
                         f"Manual launch failed to restore {mode}")
                user.PostMessageW(hwnd, 0x10, 0, 0)
                assert proc.wait(8) == 0
                print(f"Sign-in {mode} and manual restore OK", flush=True)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait()


def main(binary):
    sign_in(binary)
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        mark_release_seen(folder)
        work = folder / "test folder"
        work.mkdir()
        (folder / "native-settings.json").write_text(json.dumps({
            "autoUpdateCheck": False, "closeAction": "tray", "restoreTabs": "never",
            "localShell": "custom", "localShellCommand": 'cmd.exe /d /q /c "cd > opened.txt"',
        }))
        env = dict(os.environ, NEXSSH_DATA_DIR=tmp)

        def reopen(*args):
            subprocess.run([binary, *args], env=env, cwd=folder, check=True, timeout=18)

        launches = []
        try:
            for _ in range(5):
                launches.append(subprocess.Popen([binary], env=env))
            wait_for(lambda: sum(p.poll() is None for p in launches) == 1,
                     "More than one GUI process survived", 18)
            proc, = [p for p in launches if p.poll() is None]
            assert all(p is proc or p.returncode == 0 for p in launches)
            hwnd = wait_for(lambda: window(proc), "Missing main window")

            user.ShowWindow(hwnd, 3)  # SW_MAXIMIZE
            wait_for(lambda: user.IsZoomed(hwnd), "Could not maximize")
            reopen()
            assert user.IsZoomed(hwnd)
            user.ShowWindow(hwnd, 6)  # SW_MINIMIZE
            wait_for(lambda: user.IsIconic(hwnd), "Could not minimize")
            reopen()
            wait_for(lambda: window(proc) == hwnd and user.IsZoomed(hwnd),
                     "Original window did not return maximized")

            user.PostMessageW(hwnd, 0x10, 0, 0)  # WM_CLOSE, configured to hide in tray
            wait_for(lambda: not user.IsWindowVisible(hwnd), "Could not hide in tray")
            reopen("--cwd", work.name)
            wait_for(lambda: window(proc) == hwnd, "Original window stayed hidden")
            wait_for(lambda: (work / "opened.txt").stat().st_size, "Folder was not opened")

            user.PostMessageW(hwnd, 0x10, 0, 0)
            wait_for(lambda: not user.IsWindowVisible(hwnd), "Could not return to tray")
            user.PostMessageW(hwnd, 0x10, 0, 0)  # Quit from tray
            assert proc.wait(8) == 0
            print("Concurrent launches, maximized/minimized window, tray and --cwd OK")
        finally:
            for proc in launches:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait()


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
