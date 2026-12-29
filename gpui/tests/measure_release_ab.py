"""Isolated Windows A/B measurement of official v2.0.2 and PR 37, Remote off."""
import ctypes as c
from ctypes import wintypes as wt
import hashlib
import json
import os
from pathlib import Path
import platform
import statistics
import sys
import tempfile
import time

import psutil
from profile_ui import client
from visual import capture, click, profile, user, wait_for
from ssh_fixture import Server

out = Path('target/ab-results')
out.mkdir(exist_ok=True, parents=True)
samples = []
duration = 10
trials = 3
binaries = {'v2.0.2':Path(sys.argv[1]).resolve(), 'PR37':Path(sys.argv[2]).resolve()}
for label, binary in binaries.items():
    print('BINARY', label, binary.name, hashlib.sha256(binary.read_bytes()).hexdigest())
print('PLATFORM', platform.platform(), 'logical cores', psutil.cpu_count())


def cpu(p):
    t = p.cpu_times()
    return t.user + t.system


def measure(hwnd, trial, label, scene, fixture):
    pid = wt.DWORD()
    user.GetWindowThreadProcessId(hwnd, c.byref(pid))
    p = psutil.Process(pid.value)
    rect = wt.RECT()
    assert user.GetClientRect(hwnd, c.byref(rect))
    assert bool(user.IsIconic(hwnd)) == (scene == 'minimized')
    if trial == 1 and scene != 'minimized':
        capture(hwnd).save(out / f'{label}-{scene}.png')
    time.sleep(3.0)
    data = []
    t = time.monotonic()
    first = cpu(p)
    for i in range(1, duration * 2 + 1):
        time.sleep(max(0, t + i/2 - time.monotonic()))
        info = p.memory_info()
        data.append((info.private / 2**20, info.rss / 2**20))
    load = (cpu(p) - first) * 100 / (time.monotonic()-t)
    private = statistics.median(x[0] for x in data)
    rss = statistics.median(x[1] for x in data)
    row = dict(trial=trial,label=label,scene=scene,private=round(private,2),rss=round(rss,2),
               core=round(load,2),total_cpu=round(load/psutil.cpu_count(),3),
               width=rect.right,height=rect.bottom,threads=p.num_threads())
    if scene != 'home':
        assert len(fixture.shells)==1 and any(tr.is_active() for tr in fixture.transports)
    print('SAMPLE', json.dumps(row),flush=True)
    samples.append(row)
    with open(out/'measurements.jsonl','a',encoding='utf8') as f:
        print(json.dumps(dict(**row,memory=data)),file=f)


def run(label, trial, root):
    binary = binaries[label]
    fixture = Server(root)
    try:
        for scene in ('home','terminal'):
            with tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / 'profile'
                profile(path,fixture,'term')
                config = path / 'settings.json'
                cfg = json.loads(config.read_text())
                cfg.update(sidebarAutoHide=False)
                config.write_text(json.dumps(cfg))
                args = ['--connect','fixture'] if scene == 'terminal' else []
                with client(binary,path,*args) as hwnd:
                    if scene == 'home':
                        measure(hwnd,trial,label,scene,fixture)
                        assert not fixture.shells
                        continue
                    wait_for(lambda: fixture.shells and fixture.count('first') >= 2, 'No monitored SSH session', 20)
                    measure(hwnd,trial,label,scene,fixture)
                    user.ShowWindow(hwnd, 6)
                    wait_for(lambda: user.IsIconic(hwnd), 'Window not minimized')
                    measure(hwnd,trial,label,'minimized',fixture)
                    user.ShowWindow(hwnd, 9)
                    wait_for(lambda: not user.IsIconic(hwnd), 'Window not restored')
                    time.sleep(.5)
                    click(hwnd,97,190)
                    measure(hwnd,trial,label,'settings',fixture)
    finally:
        fixture.close()


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    (root/'home/test/docs').mkdir(parents=True)
    for trial in range(1,trials+1):
        order = list(binaries)
        if trial%2==0:
            order.reverse()
        for label in order:
            run(label,trial,root)

summary = []
for scene in ['home','terminal','minimized','settings']:
    for label in binaries:
        rows = [s for s in samples if s['scene']==scene and s['label']==label]
        assert len(rows)==trials
        summary.append(dict(scene=scene,label=label,**{k:statistics.median(r[k] for r in rows)
            for k in ('private','rss','core','total_cpu')}))
print('SUMMARY', json.dumps(summary))
with open(os.environ['GITHUB_STEP_SUMMARY'],'a',encoding='utf8') as f:
    print('### Windows A/B · official v2.0.2 vs PR #37',file=f)
    print('Remote off. Median of 3 fresh profiles per build. Local SSH fixture. Each window measured for 10 s after warmup.\n',file=f)
    print('|Scene|Build|Private MiB|Working set MiB|CPU % of one core|CPU % of machine|',file=f)
    print('|---|---|---:|---:|---:|---:|',file=f)
    for row in summary:
        print('|'+'|'.join(map(str,row.values()))+'|',file=f)
