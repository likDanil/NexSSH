"""Exercise the embedded HTTPS listener against a disposable Windows profile."""
from datetime import datetime, timedelta, timezone
from pathlib import Path
import http.client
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
from visual import capture, click, profile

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


def run(binary, path, out):
    profile(path, None, 'settings')
    ctx = tls(path)
    def call(op, token='', code=200, source=origin):
        conn = http.client.HTTPSConnection(host, port, context=ctx, timeout=5)
        conn.request('POST', '/api', json.dumps(dict(op=op)), {
            'Origin':source, 'X-NexSSH':'1', 'Content-Type':'application/json',
            'Authorization':'Bearer '+token})
        response = conn.getresponse()
        assert response.status == code, (op,response.status,code)
        assert response.getheader('Cache-Control') == 'no-store'
        raw = response.read()
        conn.close()
        return json.loads(raw) if raw else None

    with client(binary, path) as hwnd:
        click(hwnd, 97, 190)
        click(hwnd, 100, 538)
        width = capture(hwnd).width
        toggle = min(width - 82, (width + 246) // 2 + 346)
        click(hwnd, toggle, 178)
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
        for op in ('terminal','write','list','upload','allow','deny'):
            call(op, token, 400 if op == 'upload' else 403)
        call('logout', token)
        call('state', token, 401)
        click(hwnd, toggle, 178)
        with socket.socket() as s:
            s.settimeout(.5)
            assert s.connect_ex((host,port)) != 0


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory:
        run(Path(sys.argv[1]).resolve(), Path(directory) / 'profile', Path(sys.argv[2]))
