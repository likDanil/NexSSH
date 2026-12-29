"""Exercise the embedded HTTPS listener against a disposable Windows profile."""
from datetime import datetime, timedelta, timezone
from pathlib import Path
import base64
import ctypes
import http.client
import psutil
import ipaddress
import json
import socket
import ssl
import sys
import tempfile
import time

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from profile_ui import client
from visual import capture, click, profile, user, wait_for
from ssh_fixture import Server

host = '127.0.0.1'
with socket.socket() as sock:
    sock.bind((host, 0))
    port = sock.getsockname()[1]
origin = f'https://{host}:{port}'


def tls(path):
    # Trust only the temporary test certificate in this client.
    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, 'Remote fixture')])
    now = datetime.now(timezone.utc)
    cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name)
            .public_key(key.public_key()).serial_number(x509.random_serial_number())
            .not_valid_before(now - timedelta(minutes=1)).not_valid_after(now + timedelta(hours=1))
            .add_extension(x509.SubjectAlternativeName([x509.IPAddress(ipaddress.ip_address(host))]), False)
            .sign(key, hashes.SHA256()))
    (path / 'remote.pem').write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    (path / 'remote-key.pem').write_bytes(key.private_bytes(
        serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    (path / 'remote.json').write_text(json.dumps({'origin':origin, 'bind':f'{host}:{port}'}))
    return ssl.create_default_context(cafile=str(path / 'remote.pem'))


def sample(hwnd, phase):
    pid = ctypes.c_ulong()
    user.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    process = psutil.Process(pid.value)
    time.sleep(0.7)
    cpu = process.cpu_percent(interval=4.0)
    print(f'Remote sample {phase}: CPU {cpu:.1f}% of one core, private {process.memory_info().private / 2**20:.2f} MiB')


def run(binary, path, out, fixture):
    profile(path, fixture, 'term')
    settings = path / 'settings.json'
    prefs = json.loads(settings.read_text())
    prefs.update(sidebarAutoHide=False)
    settings.write_text(json.dumps(prefs))
    ctx = tls(path)
    def call(op, token='', code=200, source=origin, data=None, **fields):
        conn = http.client.HTTPSConnection(host, port, context=ctx, timeout=5)
        meta = json.dumps(dict(op=op, **fields)).encode()
        headers = {'Origin':source, 'X-NexSSH':'1', 'Content-Type':'application/json',
                   'Authorization':'Bearer '+token}
        if data is not None:
            headers['X-File'] = base64.b64encode(meta).decode()
            conn.request('POST', '/upload', data, headers)
        else:
            conn.request('POST', '/api', meta, headers)
        response = conn.getresponse()
        assert response.status == code, (op,response.status,code)
        assert response.getheader('Cache-Control') == 'no-store'
        raw = response.read()
        conn.close()
        return raw if op == 'download' else json.loads(raw) if raw else None

    with client(binary, path, '--connect', 'fixture') as hwnd:
        wait_for(lambda: fixture.shells, 'Missing SSH shell', 15)
        click(hwnd, 97, 190)
        click(hwnd, 100, 538)
        width = capture(hwnd).width
        toggle = min(width - 82, (width + 246) // 2 + 346)
        sample(hwnd, 'off')
        click(hwnd, toggle, 178)
        sample(hwnd, 'listening')
        capture(hwnd).save(out / 'remote-settings.png')
        call('pair', code=403, source='https://different.invalid')
        call('state', code=401)
        pair = call('pair')
        token = pair['token']
        assert call('state', token)['pending'] == pair['code']
        call('pair', code=409)
        call('write', token, 403)
        time.sleep(.4)
        image = capture(hwnd)
        image.save(out / 'remote-permissions.png')
        # Locate the wide confirmation button using its solid background.
        left = (width + 246) // 2 - 240
        def primary(y):
            line = [image.getpixel((left + dx, y)) for dx in range(0, 165, 12)]
            return len(set(line)) == 1 and max(line[0]) > 70
        hits = [y for y in range(410, image.height - 8) if primary(y)]
        assert len(hits) >= 20, 'No pairing confirmation button'
        click(hwnd, left + 40, hits[len(hits)//2])
        state = call('state', token)
        assert not any(state['access'].values()), 'Overview only by default'
        assert state['tabs'][0]['online']
        sample(hwnd, 'paired')
        for op in ('terminal','write','list','upload','allow','deny'):
            call(op, token, 400 if op == 'upload' else 403)
        call('logout', token)
        call('state', token, 401)

        # Pair again with explicitly selected SSH and file access.
        second = call('pair')['token']
        time.sleep(.5)
        check = min(width - 60, (width + 246) // 2 + 369)
        click(hwnd, check, 401)
        click(hwnd, check, 473)
        click(hwnd, left + 40, hits[len(hits)//2])
        state = call('state', second)
        assert state['access'] == dict(terminal=True, files=True, approvals=False)
        tab = state['tabs'][0]['id']
        assert 'METRICS_FIXTURE_TERMINAL' in call('terminal', second, tab=tab)['text']
        call('write', second, tab=tab, text='pwd')
        call('write', second, 400, tab=tab, text='pwd' + chr(10) + 'exit')
        call('write', second, 404, tab='missing', text='pwd')
        files = call('list', second, tab=tab)
        assert files['path'] == '/home/test'
        name = dict(path=files['path'], name='remote.txt', tab=tab)
        call('upload', second, data=b'from browser', **name)
        call('upload', second, 409, data=b'conflict', **name)
        assert call('download', second, **name) == b'from browser'
        assert len(fixture.shells) == 1
        click(hwnd, toggle, 326)
        call('state', second, 401)
        click(hwnd, toggle, 178)
        with socket.socket() as s:
            s.settimeout(.5)
            assert s.connect_ex((host,port)) != 0


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory) / 'server'
        (root / 'home/test/docs').mkdir(parents=True)
        fixture = Server(root)
        try:
            run(Path(sys.argv[1]).resolve(), Path(directory) / 'profile', Path(sys.argv[2]), fixture)
        finally:
            fixture.close()
