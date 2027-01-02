"""Loopback SSH and SFTP fixtures for GPUI tests."""
from collections import Counter
import errno
import os
import posixpath
import socket
import stat
import threading
import time

import paramiko


def wait_for(check, message, seconds=8):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            result = check()
            if result:
                return result
        except (OSError, ValueError, KeyError):
            pass
        time.sleep(0.04)
    raise AssertionError(message)


MARKERS = [0, 7, 15, 31, 47, 63]


def payload():
    # Keep the calibration grid at fixed row numbers while the font changes.
    # The primary screen reflows its top rows into history on resize.
    text = "\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H" + "|" * 64 + "\r\n"
    text += "".join(("\x1b[37m" if i % 2 else "\x1b[36m") + "|" * 8 for i in range(8)) + "\x1b[0m\r\n"
    text += "\x1b[1m" + "|" * 64 + "\x1b[0m"
    for row, weight in [(4, "0"), (5, "1")]:
        for col in MARKERS:
            text += f"\x1b[{row};{col+1}H\x1b[{weight}m|"
    text += "\x1b[0m\x1b[6;1H" + "|  " * 21 + "|"
    text += ("\x1b[0m\x1b[7;1HBusyBox v1.37.0 built-in shell (ash)\r\n"
             "~ # neo status\r\n\x1b[1m Checking HydraRoute Neo daemon...             \x1b[32malive.\x1b[0m\r\n"
             "~ # neo\r\n\x1b[1m Usage: /opt/bin/neo (start|stop|restart|check|status)\x1b[0m\r\n"
             "~ # UTF-8: Русский 界 e\u0301\r\n")
    return text.encode()


class Fixture:
    def __init__(self, shell_output=b"METRICS_FIXTURE_TERMINAL\r\n", metrics=None):
        self.metrics = metrics
        self.shell_output = shell_output
        self.listener = socket.socket()
        self.listener.bind(("127.0.0.1", 0))
        self.port = self.listener.getsockname()[1]
        self.listener.listen()
        self.listener.settimeout(0.2)
        self.key = paramiko.RSAKey.generate(2048)
        self.stop = threading.Event()
        self.transports = []
        self.reads = Counter()
        self.shells = []
        self.execs = []
        self.lock = threading.Lock()
        self.thread = threading.Thread(target=self.accept, daemon=True)
        self.thread.start()

    def count(self, user):
        with self.lock:
            return self.reads[user]

    def accept(self):
        while not self.stop.is_set():
            try:
                connection, _ = self.listener.accept()
            except socket.timeout:
                continue
            transport = paramiko.Transport(connection)
            self.transports.append(transport)
            transport.add_server_key(self.key)
            threading.Thread(target=self.serve, args=(transport,), daemon=True).start()

    def serve(self, transport):
        fixture = self

        class Server(paramiko.ServerInterface):
            user = ""

            def check_auth_none(self, username):
                self.user = username
                return paramiko.AUTH_SUCCESSFUL

            def get_allowed_auths(self, username):
                return "none"

            def check_channel_request(self, kind, channel_id):
                return paramiko.OPEN_SUCCEEDED if kind == "session" else paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

            def check_channel_pty_request(self, *args):
                return True

            def check_channel_window_change_request(self, *args):
                return True

            def check_channel_shell_request(self, channel):
                with fixture.lock:
                    fixture.shells.append((self.user, channel.get_id()))
                channel.sendall(fixture.shell_output)
                return True

            def check_channel_exec_request(self, channel, command):
                with fixture.lock:
                    fixture.reads[self.user] += 1
                    number = fixture.reads[self.user]
                    fixture.execs.append((self.user, channel.get_id(), command))
                if self.user == "denied":
                    return False

                def reply():
                    if self.user == "unsupported":
                        payload = b"not a Linux server\n"
                    elif fixture.metrics:
                        payload = fixture.metrics(self.user, number)
                    else:
                        busy, memory, disk, free = (20, 3, 20, 40) if self.user == "first" else (95, 6, 36, 4)
                        payload = (f"@stat\ncpu {number * busy} 0 0 {number * (100-busy)} 0 0 0 0\n"
                                   f"@mem\nMemTotal: 8388608 kB\nMemAvailable: {(8-memory)*1048576} kB\n"
                                   "SwapTotal: 2097152 kB\nSwapFree: 1048576 kB\n"
                                   "@load\n0.25 0.50 0.75 1/10 42\n@uptime\n183840.5 0\n"
                                   f"@df\nFilesystem 1024-blocks Used Available Capacity Mounted-on\n"
                                   f"/dev/test 67108864 {disk*1048576} {free*1048576} 33% /\n").encode()
                    try:
                        channel.sendall(payload)
                        channel.send_exit_status(0)
                        channel.shutdown_write()
                        channel.close()
                    except (OSError, EOFError):
                        pass

                threading.Thread(target=reply, daemon=True).start()
                return True

        channels = []
        try:
            transport.start_server(server=Server())
            while transport.is_active() and not self.stop.is_set():
                channel = transport.accept(0.2)
                if channel:
                    channels.append(channel)
        except (OSError, EOFError, paramiko.SSHException):
            pass
        finally:
            transport.close()

    def close(self):
        self.stop.set()
        self.thread.join(timeout=2)
        self.listener.close()
        for transport in self.transports:
            transport.close()


class Filesystem(paramiko.SFTPServerInterface):
    def __init__(self, server, root):
        super().__init__(server)
        self.root = root
        self.modes = {}

    def canonicalize(self, path):
        if not path.startswith("/"):
            path = "/home/test/" + path
        return posixpath.normpath(path)

    def local(self, path):
        remote = self.canonicalize(path)
        alias = "/home/test/current"
        if remote == alias or remote.startswith(alias + "/"):
            remote = "/home/test/docs" + remote[len(alias):]
        result = (self.root / remote.lstrip("/")).resolve()
        if not result.is_relative_to(self.root.resolve()):
            raise PermissionError(errno.EACCES, "Outside fixture")
        return result

    def attrs(self, path):
        attributes = paramiko.SFTPAttributes.from_stat(self.local(path).stat())
        if path in self.modes:
            attributes.st_mode = stat.S_IFMT(attributes.st_mode) | self.modes[path]
        return attributes

    def list_folder(self, path):
        try:
            entries = []
            for child in self.local(path).iterdir():
                attributes = self.attrs(posixpath.join(path, child.name))
                attributes.filename = child.name
                entries.append(attributes)
            if self.canonicalize(path) == "/home/test":
                attributes = self.attrs("/home/test/docs")
                attributes.filename = "current"
                attributes.st_mode = stat.S_IFLNK | 0o777
                entries.append(attributes)
            return entries
        except OSError as error:
            return paramiko.SFTPServer.convert_errno(error.errno)

    def stat(self, path):
        try:
            return self.attrs(path)
        except OSError as error:
            return paramiko.SFTPServer.convert_errno(error.errno)

    def lstat(self, path):
        attributes = self.stat(path)
        if self.canonicalize(path) == "/home/test/current" and isinstance(attributes, paramiko.SFTPAttributes):
            attributes.st_mode = stat.S_IFLNK | 0o777
        return attributes

    def readlink(self, path):
        return "docs"

    def open(self, path, flags, attributes):
        try:
            descriptor = os.open(self.local(path), flags, 0o644)
            mode = "r+b" if flags & os.O_RDWR else "wb" if flags & os.O_WRONLY else "rb"
            file = os.fdopen(descriptor, mode)
            handle = paramiko.SFTPHandle(flags)
            handle.readfile = file
            handle.writefile = file
            return handle
        except OSError as error:
            return paramiko.SFTPServer.convert_errno(error.errno)

    def mkdir(self, path, attributes):
        return self.operation(lambda: self.local(path).mkdir())

    def remove(self, path):
        return self.operation(lambda: self.local(path).unlink())

    def rmdir(self, path):
        return self.operation(lambda: self.local(path).rmdir())

    def rename(self, old, new):
        return self.operation(lambda: self.local(old).rename(self.local(new)))

    def chattr(self, path, attributes):
        if attributes.st_mode is not None:
            self.modes[path] = attributes.st_mode & 0o7777
        return paramiko.SFTP_OK

    @staticmethod
    def operation(callback):
        try:
            callback()
            return paramiko.SFTP_OK
        except OSError as error:
            return paramiko.SFTPServer.convert_errno(error.errno)


class Server(Fixture):
    def __init__(self, root):
        self.root = root
        super().__init__()

    def serve(self, transport):
        transport.set_subsystem_handler("sftp", paramiko.SFTPServer, Filesystem, root=self.root)
        super().serve(transport)
