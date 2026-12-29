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
from detached_s3 import Bucket, ThreadingHTTPServer, Thread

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


def check_autostart(binary, path):
    profile(path, None, 'settings')
    prefs = path / 'gpui-settings.json'
    for auto, networks, expected in [(False, '10.7.0.2', False),
                                      (True, '0.0.0.0/0', False),
                                      (True, '10.7.0.2, 172.16.4.0/24', True)]:
        prefs.write_text(json.dumps({'options': dict(remoteAutoStart=auto,
            remoteVpnEnabled=True, remoteVpnNetworks=networks)}))
        with client(binary, path) as hwnd:
            if not expected:
                assert not lan_address(hwnd)
                continue
            host = wait_for(lambda: lan_address(hwnd), 'Remote did not start with the app')
            conn = http.client.HTTPConnection(host, 7423, timeout=5)
            try:
                conn.request('GET', '/')
                response = conn.getresponse()
                assert response.status == 200 and b'NexSSH Remote' in response.read()
            finally:
                conn.close()


def run(binary, path, out, fixture, bucket_port):
    profile(path, fixture, 'term')
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        local_port = probe.getsockname()[1]
    servers = path / 'servers.json'
    config = json.loads(servers.read_text())
    config['servers'][1] = dict(config['servers'][0], id='extra', name='Another SSH',
        forwards=[dict(kind='dynamic',bindHost='127.0.0.1',bindPort=local_port)])
    servers.write_text(json.dumps(config))
    (path/'s3.json').write_text(json.dumps([dict(id='bucket',name='Test S3',bucket='builds',
        endpoint=f'http://127.0.0.1:{bucket_port}',region='us-east-1',prefix='',
        virtual_host=False,public=True,readonly=True,http=True)]))
    settings = path / 'settings.json'
    prefs = json.loads(settings.read_text())
    prefs.update(sidebarAutoHide=False)
    settings.write_text(json.dumps(prefs))
    port = 7423
    cookies = []
    def call(op, token='', code=200, source=None, data=None, cookie=None,
             agent='Android Chrome/140', **fields):
        conn = http.client.HTTPConnection(host, port, timeout=5)
        meta = json.dumps(dict(op=op, **fields)).encode()
        headers = {'Origin':source or origin, 'X-NexSSH':'1', 'Content-Type':'application/json',
                   'Authorization':'Bearer '+token}
        headers['User-Agent'] = agent
        if cookie:
            headers['Cookie'] = cookie
        if data is not None:
            headers['X-File'] = base64.b64encode(meta).decode()
            conn.request('POST', '/upload', data, headers)
        else:
            conn.request('POST', '/nexssh/resume' if op == 'resume' else '/api', meta, headers)
        response = conn.getresponse()
        assert response.status == code, (op,response.status,code)
        assert response.getheader('Cache-Control') == 'no-store'
        if header := response.getheader('Set-Cookie'):
            assert 'HttpOnly' in header and 'SameSite=Strict' in header and 'Path=/nexssh/resume' in header
            cookies.append(header.split(';')[0])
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
        # The QR overlay is modal, dismissible, and goes away when a device pairs.
        def qr_visible():
            image = capture(hwnd)
            center = image.width // 2, image.height // 2
            x, y = center
            square = image.crop((x-100, y-120, x+100, y+80))
            return sum(square.convert('L').histogram()[246:]) > 12000
        for close in ('escape', 'backdrop', 'button', 'pair'):
            click(hwnd, toggle-10, 252)
            wait_for(qr_visible, 'QR not shown')
            if close == 'pair':
                capture(hwnd).save(out / 'remote-qr.png')
                break
            if close == 'escape':
                user.PostMessageW(hwnd, 0x100, 27, 1)
                user.PostMessageW(hwnd, 0x101, 27, 0xC0000001)
            elif close == 'backdrop':
                click(hwnd, 95, 190)
            else:
                click(hwnd, width//2+145, capture(hwnd).height//2-172)
            wait_for(lambda: not qr_visible(), 'QR not dismissed')
        call('pair', code=403, source='https://different.invalid')
        call('state', code=401)
        pair = call('pair', agent='Windows Edg/140')
        wait_for(lambda: not qr_visible(), 'QR hid the pairing request')
        token = pair['token']
        assert call('state', token)['pending'] == pair['code']
        call('pair', code=409)
        call('write', token, 403)
        time.sleep(.4)
        image = capture(hwnd)
        image.save(out / 'remote-permissions.png')
        # Locate the wide confirmation button using its solid background.
        left = (width + 246) // 2 - 240
        def primary(image, y):
            line = [image.getpixel((left + dx, y)) for dx in range(0, 165, 12)]
            return len(set(line)) == 1 and max(line[0]) > 70
        def confirm_y(image):
            hits = [y for y in range(410, image.height - 8) if primary(image, y)]
            assert len(hits) >= 20, 'No pairing confirmation button'
            return hits[len(hits)//2]
        confirm = confirm_y(image)
        check = min(width - 60, (width + 246) // 2 + 369)
        click(hwnd, check, 615)
        click(hwnd, left + 40, confirm)
        state = call('state', token)
        assert state['remembered'] and len(cookies) == 1
        first_cookie = cookies[0]
        assert not any(state['access'].values()), 'Overview only by default'
        assert state['tabs'][0]['online']
        sample(hwnd, 'paired')
        assert state['tunnel'] is None and len(state['tabs']) == 1
        for op in ('terminal','write','list','upload','allow','deny','connect','forward','tunnel'):
            call(op, token, 400 if op == 'upload' else 403)
        click(hwnd, toggle-83, 393)
        call('state', token, 401)

        # Pair again with explicitly selected SSH and file access.
        second = call('pair')['token']
        time.sleep(.5)
        click(hwnd, check, 401)
        click(hwnd, check, 473)
        click(hwnd, check, 615)
        confirm = confirm_y(capture(hwnd))
        click(hwnd, (width + 246)//2 - 22, confirm-39)
        click(hwnd, check, confirm-39)
        time.sleep(.3)
        capture(hwnd).save(out / 'remote-grants.png')
        click(hwnd, left + 40, confirm)
        time.sleep(.3)
        state = call('state', second)
        assert state['access'] == dict(terminal=True, files=True, approvals=False, connect=True, tunnels=True), state['access']
        assert state['remembered'] and len(cookies) == 2
        saved = cookies[-1]
        call('resume', cookie=first_cookie, code=409)
        call('resume', cookie='nexssh_device='+'x'*43, code=401)
        time.sleep(.4)
        capture(hwnd).save(out / 'remote-devices.png')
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
        for key in ('ssh:extra','s3:bucket'):
            assert any(row.get('saved') and row['profile']==key for row in state['tabs'])
            call('connect',second,profile=key,tab=key)
            wait_for(lambda: any(t.get('profile')==key and t['online'] for t in call('state',second)['tabs']),
                     f'Failed to open {key}', 12)
        assert len(fixture.shells)==2 and Bucket.requested.is_set()
        call('connect',second,403,profile='local',tab='local')
        call('tunnel',second,409,text='start')
        call('tunnel',second,text='autoOn')
        assert call('state',second)['tunnel']['auto']
        def extra():
            return next(s for s in call('state',second)['tunnel']['sessions'] if s['name']=='Another SSH')
        f = wait_for(lambda: extra()['active'], 'No active forward')[0]
        call('forward',second,409,tab=extra()['tab'],id=f['id'],text='restart',rule=dict(f['spec'], bindPort=1))
        call('forward',second,tab=extra()['tab'],id=f['id'],text='restart',rule=f['spec'])
        f = wait_for(lambda: [r for r in extra()['active'] if r['id']!=f['id']], 'Restart failed')[0]
        call('forward',second,tab=extra()['tab'],id=f['id'],text='stop',rule=f['spec'])
        wait_for(lambda: extra()['inactive'], 'Stopped rule missing')
        call('forward',second,tab=extra()['tab'],text='start',rule=f['spec'])
        f = wait_for(lambda: extra()['active'], 'Cannot start saved rule')[0]
        with socket.socket() as probe:
            probe.bind(('127.0.0.1', 0))
            new_port = probe.getsockname()[1]
        call('forward',second,tab=extra()['tab'],id=f['id'],text='port',port=new_port,rule=f['spec'])
        wait_for(lambda: [r['spec']['bindPort'] for r in extra()['active']] == [new_port],
                 'Cannot change the local listening port')
        click(hwnd, toggle-83, 393)
        call('state', second, 401)
        restored = call('resume', cookie=saved)['token']
        assert second != restored
        assert call('state', restored)['access'] == state['access']
        call('logout', restored)
        call('resume', cookie=saved, code=401)
        restored = call('resume', cookie=first_cookie)['token']
        assert not any(call('state', restored)['access'].values())
        time.sleep(.4)
        # Find the red 'Forget' label within the first device card.
        shot = capture(hwnd).convert('RGB')
        red = [(x,y) for x in range(toggle-72, min(width, toggle+45)) for y in range(390,560)
               if (rgb := shot.getpixel((x,y)))[0] > 140 and rgb[0] > rgb[1]+40]
        assert red, 'Missing device revocation control'
        click(hwnd, *red[len(red)//2])
        call('state', restored, 401)
        call('resume', cookie=first_cookie, code=401)
        click(hwnd, toggle, 178)
        with socket.socket() as s:
            s.settimeout(.5)
            assert s.connect_ex((host,port)) != 0


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory:
        check_autostart(Path(sys.argv[1]).resolve(), Path(directory) / 'startup')
        root = Path(directory) / 'server'
        (root / 'home/test/docs').mkdir(parents=True)
        fixture = Server(root)
        try:
            with ThreadingHTTPServer(('127.0.0.1',0), Bucket) as server:
                Thread(target=server.serve_forever, daemon=True).start()
                try:
                    run(Path(sys.argv[1]).resolve(), Path(directory) / 'profile', Path(sys.argv[2]), fixture, server.server_port)
                finally:
                    server.shutdown()
        finally:
            fixture.close()
