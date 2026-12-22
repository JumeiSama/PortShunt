"""在独立 D-Bus 会话下验证已安装的 Linux 包，不动开发机的实际代理。"""
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.request

if os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted':
    raise SystemExit('Only run this in an isolated hosted runner')
arch, version = sys.argv[1:]
origin = 'http://127.0.0.1:23456'
client = urllib.request.build_opener(urllib.request.ProxyHandler({}))
with tempfile.TemporaryDirectory() as home:
    app = subprocess.Popen(['/usr/bin/portshunt'], env={**os.environ, 'HOME': home, 'WEBKIT_DISABLE_DMABUF_RENDERER': '1'})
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
            print('Verified installed Linux application', version, arch)
            break
        else:
            raise RuntimeError('Installed package did not start')
    finally:
        app.terminate()
        app.wait(10)
