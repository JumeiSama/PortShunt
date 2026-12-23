#!/usr/bin/env python3
"""以临时密钥和小型样本验证完整发行清单、离线验证和异常拒绝路径。"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parents[1]
TARGETS = {
    'darwin-aarch64': 'aarch64.app.tar.gz',
    'windows-x86_64': 'windows_x64_setup.exe',
    'windows-aarch64': 'windows_arm64_setup.exe',
    'linux-x86_64': 'linux_amd64.deb',
    'linux-aarch64': 'linux_arm64.deb',
}


def check(root):
    # 测试只在临时目录签名。去除可能继承到的生产凭据，签名 CLI 的输出也不写入日志。
    key = root / 'fixture.key'
    env = {k: v for k, v in os.environ.items() if not k.startswith('TAURI_SIGNING_')}
    env.update(TAURI_SIGNING_PRIVATE_KEY_PATH=str(key), TAURI_SIGNING_PRIVATE_KEY_PASSWORD='')
    signer = ['cargo', 'tauri', 'signer']

    def sign_tool(*args):
        subprocess.run([*signer, *args], check=True, env=env, cwd=root, stdout=subprocess.DEVNULL)

    sign_tool('generate', '--ci', '--write-keys', key)
    cfg = json.loads((ROOT / 'tauri.conf.json').read_text())
    version = cfg['version']
    cfg['plugins']['updater']['pubkey'] = (root / 'fixture.key.pub').read_text().strip()
    (root / 'tauri.conf.json').write_text(json.dumps(cfg))
    (root / 'scripts').mkdir()
    script = root / 'scripts/sign-update.mjs'
    shutil.copyfile(ROOT / 'scripts/sign-update.mjs', script)
    output = root / 'dist' / ('v' + version)
    output.mkdir(parents=True)
    prefix = 'PortShunt_' + version + '_'
    files = [output / (prefix + suffix) for suffix in
             [*TARGETS.values(), 'arm64_adhoc.dmg']]

    def run(*args, rejection=None):
        result = subprocess.run(['node', script, *args], cwd=root, env=env, text=True, capture_output=True)
        if rejection is None:
            assert result.returncode == 0, result.stderr
        else:
            # 只接受预期的拒绝原因，避免把 CLI 故障当成负向场景通过。
            assert result.returncode != 0 and rejection in result.stderr, (args, result.stderr)

    for item in files:
        item.write_bytes(item.name.encode())
        digest = hashlib.sha256(item.read_bytes()).hexdigest()
        Path(str(item) + '.sha256').write_text(f'{digest}  {item.name}\n')
    # 单独传入已停止分发的安装包，也必须在签名前被拒绝。
    run('--verify', output / (prefix + 'x86_64_adhoc.dmg'), rejection='不支持的安装包名')
    a, b = files[:2]
    a.write_bytes(b'changed')
    run('--release', rejection='SHA-256')
    assert len(list(output.iterdir())) == 2 * len(files)
    a.write_bytes(a.name.encode())
    run('--release')
    manifest = output / 'latest.json'
    published = json.loads(manifest.read_text())
    assert set(published['platforms']) == set(TARGETS) and len(list(output.iterdir())) == 3 * len(files) + 1
    assert published['version'] == version
    for target, suffix in TARGETS.items():
        asset = published['platforms'][target]
        name = prefix + suffix
        assert asset['url'] == f'https://github.com/JumeiSama/PortShunt/releases/download/v{version}/{name}'
        assert asset['signature'] == (output / (name + '.sig')).read_text().strip()

    # 保留有效的旧版本签名以检查版本绑定，再移走测试私钥，验证离线模式只需公钥。
    original = a.read_bytes()
    signature = Path(str(a) + '.sig')
    good = signature.read_bytes()
    sign_tool('sign', '-f', key, '--app-version', '0.0.1', a)
    key.unlink()
    run('--verify', a, rejection='签名与应用公钥')
    signature.write_bytes(good)
    run('--verify', a)
    run('--verify', *reversed(files))
    run('--verify', a, a, rejection='重复目标')
    a.write_bytes(b'changed')
    run('--verify', a, rejection='签名与应用公钥')
    # 另一架构的文件及配套签名也有效，但 Tauri 受保护的原始文件名不同。
    a.write_bytes(b.read_bytes())
    signature.write_bytes(Path(str(b) + '.sig').read_bytes())
    run('--verify', a, rejection='签名与应用公钥')
    a.write_bytes(original)
    signature.write_bytes(good)
    published['platforms']['darwin-aarch64']['url'] = published['platforms']['windows-x86_64']['url']
    manifest.write_text(json.dumps(published))
    run('--verify', *files, rejection='更新清单与已签名产物不一致')
    print('OK · 6 个文件、5 个升级目标、仅公钥验证、摘要、内容、版本、架构、重复目标和清单不一致检查')


if __name__ == '__main__':
    with TemporaryDirectory() as tmp:
        check(Path(tmp))
