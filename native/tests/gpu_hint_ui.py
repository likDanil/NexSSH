"""Renderer selection regression using isolated data.
Build with SLINT_EMIT_DEBUG_INFO=1 and --features slint/mcp.
Run: uv run --with paramiko --with pillow native/tests/gpu_hint_ui.py
"""
import sys, os, json, socket, tempfile, subprocess, time
from pathlib import Path
sys.path.insert(0, str(Path('native/tests').resolve()))
from settings_ui import Inspector, wait_for

with tempfile.TemporaryDirectory(prefix='nexssh-gpu-hint-') as folder:
    Path(folder,'settings.json').write_text(json.dumps({'language':'ru','gpuAcceleration':False,'autoUpdateCheck':False,'agentsEnabled':False,'explorerMenu':False,'restoreTabs':'never','closeAction':'quit'}),encoding='utf-8')
    with socket.socket() as s:
        s.bind(('127.0.0.1',0)); port=s.getsockname()[1]
    env=dict(os.environ,NEXSSH_DATA_DIR=folder,SLINT_MCP_PORT=str(port))
    env.pop('SLINT_BACKEND',None)
    p=subprocess.Popen([str(Path('target/debug/nexssh-slint.exe').resolve())],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        ui=Inspector(port)
        ui.press('Настройки')
        ui.press('Терминал','Tab')
        assert not ui.find('Перезапустить')
        ui.press('GPU · Ускоренный')
        ui.press('Перезапустить')
        wait_for(lambda:ui.find('Перезапустить NexSSH?', 'Text'), 'Missing restart confirmation')
        ui.press('Отмена')
        ui.press('CPU · Экономичный')
        wait_for(lambda:not ui.find('Перезапустить'), 'Restart action remained after undo')
        assert not json.loads(Path(folder,'native-settings.json').read_text(encoding="utf-8"))['gpuAcceleration']
        print('PASS: renderer selection, restart cancellation and undo')
    finally:
        p.terminate();p.wait(timeout=5)
