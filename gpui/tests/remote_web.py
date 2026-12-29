"""Render the production assets against deterministic, synthetic browser responses."""
import json
from pathlib import Path
from playwright.sync_api import sync_playwright

assets = Path(__file__).resolve().parents[1] / 'src/remote/web'
out = Path('target/remote')
out.mkdir(exist_ok=True, parents=True)
base = 'http://192.168.1.20:7423'
graph = [[[i*2, v] for i, v in enumerate(
    [13,12,12,10,11,10,4,9,8,12,11,10,12,10,10,9,11,6,9,8,9,8,9,4,6,3,6,6,8,7,8])]]
def server(uid, name, cpu, ram, disk, rate):
    return dict(id=str(uid), name=name, type='SSH', online=True, root='', writable=True,
                metrics=dict(cpu=f'{cpu}%', memory=['4 GB', ram], disk=['50 GB', disk],
                             graph=graph if uid==1 else [[[x, 15-(15-y)*0.46] for x,y in graph[0][::-1]]], network=rate, uptime='12 дн. 4 ч.'))

rule = dict(id=7, description='127.0.0.1:8080 → localhost:80',
            spec=dict(kind='local',bindHost='127.0.0.1',bindPort=8080,targetHost='localhost',targetPort=80))
data = dict(english=False, access=dict(terminal=True, files=True, approvals=True, connect=True, tunnels=True),
            tunnel=dict(configured=True, running=True, phase='tunnel.ready', auto=False,
                        sessions=[dict(tab='1',name='Frankfurt VPS',active=[rule],inactive=[])]),
            tabs=[server(1, 'Frankfurt VPS', 32, .62, .38, '↓ 2.4 MB/s  ↑ 810 KB/s'),
                  server(2, 'Backup Node', 14, .39, .72, '↓ 940 KB/s  ↑ 120 KB/s'),
                  dict(id='ssh:test',profile='ssh:test',type='SSH',online=False,saved=True,name='Archive'),
                  dict(id='s3:test',profile='s3:test',type='S3',online=False,saved=True,name='Photos'),
                  dict(id='18446744073709551614', name='Build Storage', type='S3', online=True,
                       writable=False, root='builds')],
            requests=[dict(id=55, server='Frankfurt VPS', agent='ChatGPT', tab='', tool='run_command',
                           detail='systemctl status nginx', seconds=82)],
            activity=[dict(id=3, agent='ChatGPT', server='Backup Node', at=1798450360000,
                           tool='list_files', status='done')],
            transfers=[{'name':'backup.tar.gz','from':'Frankfurt VPS','to':'Backup Node',
                        'size':66000000,'sent':24000000,'status':'running'}])
calls = []
def route(req):
    path = req.request.url.removeprefix(base)
    if path == '/nexssh/resume':
        assert req.request.post_data_json == {'op':'resume'}
        if data.get('remembered'):
            return req.fulfill(json={'token':'fixture'})
        return req.fulfill(status=401)
    if path == '/api':
        payload = req.request.post_data_json
        op = payload['op']
        calls.append(payload)
        if op == 'pair':
            return req.fulfill(json={'token':'fixture','code':'048914'})
        assert req.request.headers['authorization'] == 'Bearer fixture'
        if op == 'state':
            return req.fulfill(json=data)
        if op == 'list':
            rows = [dict(name=name, folder=True, path='/home/test/'+name) for name in ('assets','configs','docs','releases')]
            rows += [dict(name='backup.tar.gz',folder=False,file=True,size=2872000),
                     dict(name='deploy.sh',folder=False,file=True,size=4230),
                     dict(name='nginx.conf',folder=False,file=True,size=1350)]
            return req.fulfill(json=dict(path='/home/test',items=rows,total=len(rows)))
        if op == 'terminal':
            return req.fulfill(json={'text':'test@frankfurt:~$ uptime\n 14:32:01 up 12 days, 4:27\ntest@frankfurt:~$ '})
        if op in ('deny','allow'):
            assert payload['id'] == 55
            data['requests'] = []
        return req.fulfill(json={})
    if path == '/logo.png':
        return req.fulfill(path=assets.parents[3] / 'ui/src/assets/logo.png')
    if path in ('/', '/app.js', '/app.css', '/manifest.webmanifest'):
        return req.fulfill(path=assets / (path[1:] or 'index.html'))
    return req.abort()

with sync_playwright() as p:
    browser = p.chromium.launch(channel='chrome')
    page = browser.new_page(viewport={'width':390,'height':844}, locale='ru-RU', service_workers='block')
    page.set_default_timeout(5500)
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    page.route('**/*', route)
    page.goto(base)
    assert not page.evaluate('window.isSecureContext')
    page.wait_for_selector('[data-a=pair]')
    shot_path = out / 'pair.png'
    page.screenshot(path=shot_path, animations='disabled')
    def click(action):
        page.locator('[data-a="'+action+'"]').first.click()
    def shot(name):
        page.screenshot(path=out / (name+'.png'), animations='disabled')
        assert page.evaluate('document.body.scrollWidth <= innerWidth'), name
    def go(key):
        page.locator('nav [data-view="'+key+'"]').click()
    click('pair')
    page.wait_for_selector('.code')
    page.wait_for_selector('.server')
    shot('overview')
    for kind in ['ssh','s3']:
        page.locator('[data-tab="'+kind+':test"]').click()
        click('connect')
        page.wait_for_timeout(150)
        assert any(c['op']=='connect' and c['profile']==kind+':test' for c in calls)
    click('settings')
    shot('settings')
    page.locator('[data-a=tunnel][data-op=restart]').click()
    page.locator('[data-a=forward][data-op=port]').click()
    page.fill('#forward-port','8888')
    click('change-port')
    page.wait_for_timeout(150)
    assert any(c['op']=='tunnel' and c['text']=='restart' for c in calls)
    assert any(c['op']=='forward' and c['port']==8888 and c['rule']==rule['spec'] for c in calls)
    go('folder')
    page.wait_for_selector('[data-a=item]')
    shot('files')
    page.locator('[data-a="item"]').last.click()
    assert page.locator('#sheet h3').inner_text() == 'nginx.conf'
    click('close')
    go('terminal')
    page.get_by_text('test@frankfurt', exact=False).first.wait_for()
    shot('terminal')
    page.fill('#cmd','pwd')
    page.press('#cmd','Enter')
    page.wait_for_function("document.querySelector('#cmd').value === ''")
    assert any(c['op']=='write' and c['text']=='pwd' for c in calls)
    go('transfer')
    shot('transfers')
    go('ai')
    shot('agents')
    click('review')
    assert not any(c['op']=='allow' for c in calls)
    click('allow')
    page.wait_for_selector('[data-a=review]', state='hidden')
    assert sum(c['op']=='allow' for c in calls)==1
    go('home')
    for width in (320, 768, 1366):
        page.set_viewport_size({'width':width,'height':805})
        assert page.evaluate('document.body.scrollWidth <= innerWidth')
    data['tabs'][0]['name'] = '<img src=x>'
    page.locator('nav [data-view=home]').click()
    page.get_by_text('<img src=x>', exact=True).wait_for()
    assert page.locator('main img').count() == 0
    click('settings')
    click('device')
    click('logout')
    page.wait_for_selector('[data-a=pair]')
    data['remembered'] = True
    page.reload()
    page.wait_for_selector('.server')
    assert sum(c['op']=='pair' for c in calls)==1
    click('settings')
    click('device')
    assert 'забыть' in page.locator('[data-a=logout]').inner_text()
    click('logout')
    page.wait_for_selector('[data-a=pair]')
    assert not errors, errors
    browser.close()
