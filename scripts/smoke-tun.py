"""仅在一次性 CI 虚拟机中改变路由。两个回环 HTTP 服务器用不同正文识别线路，不依赖公网代理。"""
import http.client
import json
import os
import secrets
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

if os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted':
    raise SystemExit('Run only on an isolated hosted runner')

ORIGIN = 'http://127.0.0.1:23456'
ADDRESS = '192.0.2.12'
client = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def api(endpoint, **data):
    request = urllib.request.Request(ORIGIN + '/api/' + endpoint,
                                     data=None if endpoint in ('state','traffic') else json.dumps(data).encode(),
                                     headers={'Origin': ORIGIN, 'X-PortShunt-UI': '1', 'Content-Type': 'application/json'})
    try:
        # Windows 的系统提权最长允许 100 秒。保留后端自己的超时和完整转发断言，
        # 让助手完成失败回收，避免客户端先断开导致第二个请求同时修改路由。
        with client.open(request, timeout=195 if endpoint == 'tun' else 60) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.loads(error.read())
        # 在隔离的测试配置中只输出失败阶段，便于区分控制器、驱动和路由超时。
        raise RuntimeError(f"{endpoint}: {payload.get('error', error.code)}") from error


class Exit(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        # 只报告本脚本主动发起的断言，避免把 runner 自身的后台请求写入日志。
        pass

    def do_CONNECT(self):
        self.send_response(200)
        self.end_headers()
        self.close_connection = False
        self.handle_one_request()

    def do_GET(self):
        self.send_response(200)
        if self.path.endswith('/meter'):
            # 保持连接跨越多个采样周期，确保测试覆盖真实发起进程，而非瞬时短连接。
            self.send_header('Content-Length', '65537')
            self.end_headers()
            self.wfile.write(b'x' * 65536)
            time.sleep(3)
            self.wfile.write(b'!')
            return
        self.send_header('Content-Length', str(len(self.server.label)))
        self.end_headers()
        self.wfile.write(self.server.label)


def check(label, port=None):
    # 无显式代理时直连文档保留地址。只有真实网卡拦截并交给测试出口才能拿到指定正文。
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=7) if port else http.client.HTTPConnection(ADDRESS, 18080, timeout=7)
    try:
        conn.request('GET', 'http://' + ADDRESS + ':18080/' if port else '/')
        actual = conn.getresponse().read()
        assert actual == label, (actual, label)
    finally:
        conn.close()


def verify_owner(read_apps, port=None):
    # 仅验证本脚本自己的测试连接，避免记录 runner 的其他应用或目标。
    def count():
        return sum(n for name, n in read_apps().items() if 'python' in name.lower())
    before = count()
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=8) if port else http.client.HTTPConnection(ADDRESS, 18080, timeout=8)
    try:
        conn.request('GET', 'http://' + ADDRESS + ':18080/meter' if port else '/meter')
        resp = conn.getresponse()
        assert len(resp.read(65536)) == 65536
        time.sleep(1.5)
        assert count() > before, 'TCP client was not identified in usage'
        if sys.platform == 'win32' and port:
            # 系统代理入口有确定的发起进程，可以核对端口和进程，不对 TUN 的推断强加同一条件。
            rows = api('monitor', scope='system', action='list')['connections']
            assert any('python' in (row['process'] or '').lower() and str(port) in row['entry'] for row in rows)
            history = api('history', scope='system', period='today', action='list')['totals']
            assert history['download'] >= 65536 and any('python' in app.lower() for app in history['apps'])
            assert sum(history['nodes'].values()) <= history['download'] + history['upload']
            print('Live application, entry and traffic history passed', flush=True)
        assert resp.read() == b'!'
        print('Verified originating application via', 'system proxy' if port else 'TUN', flush=True)
    finally:
        conn.close()


def windows_progress(done):
    # 只报告隔离 runner 上受测进程的数量和 CPU 时间。命令行含有一次性会话口令，
    # 不导出进程参数、WebView 内容、网络目标或内核运行日志。
    while not done.wait(15):
        try:
            subprocess.run(['powershell.exe', '-NoProfile', '-NonInteractive', '-Command',
                            "Get-Process portshunt,mihomo -ErrorAction SilentlyContinue | "
                            "Select-Object ProcessName,Id,CPU,StartTime | Format-Table"], timeout=12)
        except subprocess.TimeoutExpired:
            print('Unable to read process times within 12s', flush=True)


def windows():
    api('import', links=json.dumps({'proxies': nodes,
        'proxy-groups': [{'name': 'Demo', 'type': 'select', 'proxies': ['alpha', 'bravo']}],
        'rules': ['IP-CIDR,' + ADDRESS + '/32,Demo,no-resolve', 'MATCH,DIRECT']}))
    imported = api('state')
    ids = [n['id'] for n in imported['nodes']]
    assert len(ids) == 2
    api('nodes/enabled', ids=ids, enabled=True)
    api('start')
    try:
        api('system-proxy', action='mode', mode='rule')
        print('Enabling Windows TUN with two isolated test exits', flush=True)
        api('tun', enable=True)
        state = api('state')
        assert state['tun']['enabled'] and not state['systemProxy'].get('nodeId')
        print('TUN ready', state['tun'], flush=True)
        def read_apps():
            system = api('traffic')['usage']['system']
            assert sum(system['apps'].values()) <= system['total']
            return system['apps']
        verify_owner(read_apps)
        for index, label in enumerate(labels):
            api('system-proxy', action='select', source=imported['catalog']['source'], group='group:Demo', member=ids[index])
            check(label)
            for n, fixed in zip(state['nodes'], labels):
                check(fixed, n['localPort'])
        # 覆盖一次周期性路由检查，同时验证切换系统代理不会关闭隧道。
        api('system-proxy', action='enable')
        try:
            assert api('state')['systemProxy']['nodeId']
            port = api('state')['systemProxy']['port']
            verify_owner(read_apps, port)
            # 先切独立规则内核，再重启固定端口。检查真实流量仍到达各自测试出口。
            for scope in ('system', 'ports'):
                print('Restarting', scope, flush=True)
                assert api('cores/restart', scope=scope)['restarted']
                current = api('state')
                assert current['systemProxy']['port'] == port and current['tun']['enabled']
                check(labels[-1])
                check(labels[-1], port)
                for n, fixed in zip(state['nodes'], labels):
                    check(fixed, n['localPort'])
            print('Independent restarts preserved system, TUN and fixed routes', flush=True)
        finally:
            api('system-proxy', action='disable')
        time.sleep(25)
        health = api('state')['tun']
        assert health['enabled'] and not health.get('warning'), health
        check(labels[-1])
    finally:
        try:
            api('tun', enable=False)
            assert not api('state')['tun']['enabled']
            for n, fixed in zip(api('state')['nodes'], labels):
                check(fixed, n['localPort'])
        finally:
            api('stop')


def unix_session():
    # CI 没有图形授权对话框。只在此脚本用 runner 的 sudo 启动同一个会话入口。
    # 规则内核保持普通用户身份，使用与客户端相同的接口绑定和本地 mixed-port。
    import tempfile
    def route():
        if sys.platform == 'linux':
            return json.loads(subprocess.check_output(['ip', '-j', '-4', 'route', 'get', ADDRESS]))[0]['dev']
        text = subprocess.check_output(['/sbin/route', '-n', 'get', ADDRESS], text=True)
        return next(line.split(':')[-1].strip() for line in text.splitlines() if 'interface:' in line)
    original = route()
    with tempfile.TemporaryDirectory() as root, socket.socket() as server:
        engines = []
        ports = []
        server.bind(('127.0.0.1', 0))
        server.listen()
        server.settimeout(25)
        nonce = secrets.token_hex(16)
        try:
            for node in nodes:
                with socket.socket() as s:
                    s.bind(('127.0.0.1', 0))
                    ports.append(s.getsockname()[1])
                folder = os.path.join(root, node['name'])
                os.mkdir(folder)
                engine = subprocess.Popen([sys.argv[2], '-d', folder, '-f', '-'], stdin=subprocess.PIPE)
                engines.append(engine)
                engine.stdin.write(json.dumps({'mixed-port': ports[-1], 'interface-name': original,
                                               'proxies': [node], 'rules': ['IP-CIDR,' + ADDRESS + '/32,' + node['name'] + ',no-resolve', 'MATCH,DIRECT']}).encode())
                engine.stdin.close()
            for abrupt in [False, True]:
                helper = subprocess.Popen(['sudo', '-n', sys.argv[1], '--tun-session', str(server.getsockname()[1]), nonce])
                with server.accept()[0] as stream:
                    stream.settimeout(40)
                    assert stream.recv(32, socket.MSG_WAITALL).decode() == nonce
                    # 正常退出覆盖高级设置帧，断开父进程覆盖旧协议。两种情况下都应还原路由。
                    if abrupt:
                        stream.sendall(b'\x00')
                    else:
                        options = json.dumps({'stack':'mixed','mtu':1420,'excludeAddress':'198.51.100.0/24'}).encode()
                        stream.sendall(b'\x02' + len(options).to_bytes(2,'big') + options)
                    def switch(port):
                        stream.sendall(port.to_bytes(2, 'big'))
                        reply = stream.recv(40, socket.MSG_WAITALL)
                        assert reply[:1] == b'\x01', reply
                        return reply[1:].rstrip(b'\0').decode()
                    def read_apps():
                        stream.sendall((3).to_bytes(2, 'big'))
                        length = int.from_bytes(stream.recv(4, socket.MSG_WAITALL), 'big')
                        assert 0 < length <= 512 * 1024
                        return json.loads(stream.recv(length, socket.MSG_WAITALL))["apps"]
                    for label, port in zip(labels, ports):
                        device = switch(port)
                        assert device == route() and (device == 'PortShunt' if sys.platform == 'linux' else device.startswith('utun'))
                        print('TUN ready', device, flush=True)
                        if label == labels[0] and not abrupt:
                            verify_owner(read_apps)
                        check(label)
                        for fixed, listener in zip(labels, ports):
                            check(fixed, listener)
                    if not abrupt:
                        switch(0)
                assert helper.wait(20) == 0 and route() == original
                print('Route restored after', 'EOF' if abrupt else 'stop', flush=True)
        finally:
            for engine in engines:
                engine.terminate()
                engine.wait(8)


labels = [b'alpha', b'bravo']
nodes = []
for label in labels:
    local = ThreadingHTTPServer(('127.0.0.1', 0), Exit)
    local.label = label
    threading.Thread(target=local.serve_forever, daemon=True).start()
    nodes.append({'name': label.decode(), 'type': 'http', 'server': '127.0.0.1', 'port': local.server_port})
if sys.platform == 'win32':
    done = threading.Event()
    threading.Thread(target=windows_progress, args=(done,), daemon=True).start()
    try:
        windows()
    finally:
        done.set()
elif sys.platform in ('darwin','linux'):
    unix_session()
else:
    raise SystemExit('unsupported platform')
print('TUN routing, exit switching, fixed ports and shutdown passed')
