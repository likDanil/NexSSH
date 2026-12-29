"""End-to-end direct helper test. Run as a non-root Linux user with OpenSSH."""
import getpass
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import time


def exercise(folder):
    worker = (Path(__file__).parents[1] / "src/transfers/direct.py").read_text()
    for key in ["host", "client"]:
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", folder / key], check=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    known = folder / "known_hosts"
    host_key = (folder / "host.pub").read_text()
    known.write_text(f"[127.0.0.1]:{port} {host_key}")
    # Direct the test SSH client to disposable keys without changing ~/.ssh.
    wrapper = folder / "ssh"
    wrapper.write_text(
        '#!/bin/sh\nexec /usr/bin/ssh -i "$TEST_KEYS/client" '
        '-o "UserKnownHostsFile=$TEST_KEYS/known_hosts" -o GlobalKnownHostsFile=/dev/null "$@"\n')
    wrapper.chmod(0o700)
    cfg = folder / "sshd_config"
    cfg.write_text(f"""ListenAddress 127.0.0.1
Port {port}
HostKey {folder}/host
AuthorizedKeysFile {folder}/client.pub
AuthenticationMethods publickey
PidFile {folder}/pid
PasswordAuthentication no
KbdInteractiveAuthentication no
DisableForwarding yes
PermitTTY no
UsePAM no
""")
    process = subprocess.Popen(["/usr/sbin/sshd", "-e", "-D", "-f", cfg])
    try:
        for _ in range(50):
            if (folder / "pid").exists():
                break
            assert process.poll() is None, "sshd stopped"
            time.sleep(0.05)
        src = folder / "test ' $ shell юникод.bin"
        stage = folder / "target ' test.part"
        marker = secrets.token_bytes(32)
        stage.write_bytes(marker)

        def run(challenge):
            data = ["127.0.0.1", port, getpass.getuser(), str(src), str(stage),
                    src.stat().st_size, challenge.hex()]
            script = worker + f"\nprint(transfer(json.loads({json.dumps(json.dumps(data))})), flush=True)\n"
            return subprocess.run(["python3", "-I", "-"], text=True, input=script, timeout=25,
                                  env=dict(os.environ, TEST_KEYS=str(folder),
                                           PATH=f"{folder}:{os.environ['PATH']}"),
                                  stdout=subprocess.PIPE, check=True).stdout.splitlines()

        src.write_bytes(secrets.token_bytes(4 * 1024 * 1024 + 123))
        assert run(secrets.token_bytes(32)) == ["UNAVAILABLE"]
        assert stage.read_bytes() == marker, "Data sent before destination verification"
        output = run(marker)
        assert output[0] == "READY" and output[-1] == "VERIFIED", output
        assert src.read_bytes() == stage.read_bytes()
        stage.write_bytes(marker)
        src.write_bytes(b"")
        assert run(marker)[-1] == "VERIFIED"
        assert stage.read_bytes() == b""
        known.write_text("")
        stage.write_bytes(marker)
        assert run(marker) == ["UNAVAILABLE"]
        assert stage.read_bytes() == marker
        print("Direct SSH copy, empty file, untrusted host and wrong receiver checks passed")
    finally:
        process.terminate()
        process.wait(timeout=5)


if __name__ == "__main__":
    # OpenSSH checks every parent up to the home directory. Keep StrictModes enabled.
    with tempfile.TemporaryDirectory(dir=Path.home()) as temp:
        exercise(Path(temp))
