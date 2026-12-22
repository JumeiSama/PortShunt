"""在独立 D-Bus 会话下验证已安装的 Linux 包，不动开发机的实际代理。"""
import json
import os
import subprocess
import sys
from pathlib import Path
import tempfile
import time
import urllib.request

if os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted':
    raise SystemExit('Only run this in an isolated hosted runner')
arch, version = sys.argv[1:]
origin = 'http://127.0.0.1:23456'
client = urllib.request.build_opener(urllib.request.ProxyHandler({}))
with tempfile.TemporaryDirectory() as home:
    assert any('x-scheme-handler/portshunt' in path.read_text() for path in Path('/usr/share/applications').glob('*.desktop'))
    env = {**os.environ, 'HOME': home, 'WEBKIT_DISABLE_DMABUF_RENDERER': '1'}
    app = subprocess.Popen(['/usr/bin/portshunt'], env=env)
    try:
        for attempt in range(45):
            if app.poll() is not None:
                raise RuntimeError(f'Unexpected exit {app.returncode}')
            try:
                with client.open(origin + '/api/state', timeout=2) as response:
                    state = json.load(response)
            except OSError:
                time.sleep(1)
                continue
            assert state['version'] == version and state['platform'] == 'linux'
            assert state['cores']['target'] == 'linux-' + arch and len(state['cores']['cores']) == 1
            assert state['cores']['cores'][0]['name'] == 'mihomo'
            with client.open(origin + '/', timeout=3) as response:
                assert b'preferences.js' in response.read()
            # 协议唤起第二实例时，只交给主窗口确认，不能自动请求或订阅外部地址。
            subprocess.run(['/usr/bin/portshunt', 'portshunt://import?url=https%3A%2F%2Fexample.invalid%2Fdemo'], env=env, check=True, timeout=15)
            for _ in range(12):
                with client.open(origin + '/api/state', timeout=3) as response:
                    after = json.load(response)
                if after['hasImport']:
                    break
                time.sleep(0.25)
            assert after['hasImport'] and not after['subscriptions']
            print('Verified installed Linux application and single-instance import', version, arch)
            break
        else:
            raise RuntimeError('Installed package did not start')
    finally:
        app.terminate()
        app.wait(10)
