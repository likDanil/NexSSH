"""Exercise the automatic LAN HTTP listener against a disposable Windows profile."""
from pathlib import Path
import base64
import ctypes
import http.client
import psutil
import ipaddress
import json
import socket
import sys
import tempfile
import time

from profile_ui import client
from visual import capture, click, profile, user, wait_for
from ssh_fixture import Server

def lan_address(hwnd):
    pid = ctypes.c_ulong()
    user.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    sockets = psutil.Process(pid.value).net_connections(kind='tcp4')
    matches = [s.laddr.ip for s in sockets if s.status == psutil.CONN_LISTEN and s.laddr.port == 7423]
    if not matches:
        return None
    assert len(matches) == 1
    ip = ipaddress.IPv4Address(matches[0])
    assert ip.is_private and not (ip.is_loopback or ip.is_unspecified or ip.is_link_local)
    return str(ip)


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
    port = 7423
    def call(op, token='', code=200, source=None, data=None, **fields):
        conn = http.client.HTTPConnection(host, port, timeout=5)
        meta = json.dumps(dict(op=op, **fields)).encode()
        headers = {'Origin':source or origin, 'X-NexSSH':'1', 'Content-Type':'application/json',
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
        assert not lan_address(hwnd)
        sample(hwnd, 'off')
        click(hwnd, toggle, 178)
        host = wait_for(lambda: lan_address(hwnd), 'No LAN listener')
        origin = f'http://{host}:{port}'
        assert not (path / 'remote.json').exists()
        conn = http.client.HTTPConnection(host, port, timeout=5)
        conn.request('GET', '/')
        home = conn.getresponse()
        assert home.status == 200 and b'NexSSH Remote' in home.read()
        conn.close()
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
