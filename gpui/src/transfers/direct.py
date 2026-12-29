"""Run on the source via an existing SSH exec channel. No credentials in the job."""
import hashlib
import json
import os
import shlex
import stat
import subprocess
import sys
import time

# The destination must see the same fresh staging file as our SFTP session.
# Return its random contents *before* the source can start sending payload.
RECEIVER = r'''
import hashlib, json, os, stat, sys
path, size = json.loads(sys.stdin.buffer.readline(65536))
fd = os.open(path, os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK)
with os.fdopen(fd, 'r+b') as out:
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size != 32:
        sys.exit(1)
    print(out.read(32).hex(), flush=True)
    if sys.stdin.buffer.read(1) != b'+':
        sys.exit(1)
    out.seek(0)
    out.truncate()
    digest = hashlib.sha256()
    while size:
        data = sys.stdin.buffer.read(min(size, 262144))
        if not data:
            sys.exit(1)
        out.write(data)
        digest.update(data)
        size -= len(data)
    out.flush()
    os.fsync(fd)
print(digest.hexdigest(), flush=True)
'''


def transfer(job):
    host, port, user, source, stage, size, challenge = job
    command = ["ssh", "-F", "/dev/null", "-T", "-a", "-oBatchMode=yes",
               "-oStrictHostKeyChecking=yes", "-oConnectTimeout=7",
               "-oServerAliveInterval=15", "-oServerAliveCountMax=3",
               "-oIdentityAgent=none", "-p", str(port), "-l", user,
               "--", host, "python3 -I -c " + shlex.quote(RECEIVER)]
    fd = os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as src:
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode) or before.st_size != size:
            raise ValueError("source changed")
        try:
            proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        except FileNotFoundError:
            return "UNAVAILABLE"
        try:
            try:
                proc.stdin.write((json.dumps([stage, size]) + "\n").encode())
                proc.stdin.flush()
                if proc.stdout.readline(100).strip() != challenge.encode():
                    return "UNAVAILABLE"
            except BrokenPipeError:
                return "UNAVAILABLE"
            print("READY", flush=True)
            proc.stdin.write(b"+")
            digest = hashlib.sha256()
            done = 0
            last = time.monotonic()
            while done < size:
                data = src.read(min(262144, size - done))
                if not data:
                    raise ValueError("short read")
                proc.stdin.write(data)
                digest.update(data)
                done += len(data)
                if time.monotonic() - last >= 0.25:
                    print(done, flush=True)
                    last = time.monotonic()
            proc.stdin.close()
            check = proc.stdout.readline(100).strip()
            after = os.fstat(fd)
            if (proc.wait() != 0 or check != digest.hexdigest().encode()
                    or before.st_mtime_ns != after.st_mtime_ns or size != after.st_size):
                raise ValueError("verification failed")
            return "VERIFIED"
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            proc.stdout.close()
