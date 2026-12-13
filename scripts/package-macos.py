#!/usr/bin/env python3
"""在 Apple Silicon Mac 上构建预览包，或使用钥匙串中的 Developer ID 完成公证。"""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BUNDLE = ROOT / 'target/release/bundle'
CONFIG = json.loads((ROOT / 'tauri.conf.json').read_text())
NAME = CONFIG['productName']
VERSION = CONFIG['version']


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--identity', help='Developer ID Application 证书名称或 SHA-1')
    parser.add_argument('--profile', help='notarytool 在钥匙串中保存的配置名')
    args = parser.parse_args()
    if bool(args.identity) != bool(args.profile):
        parser.error('正式打包需同时指定 --identity 和 --profile')
    if platform.system() != 'Darwin' or platform.machine() != 'arm64':
        parser.error('内置辅助程序需要 Apple Silicon Mac')
    if args.identity:
        identities = subprocess.check_output(['security', 'find-identity', '-p', 'codesigning', '-v'], text=True)
        if not any(args.identity in line and 'Developer ID Application:' in line for line in identities.splitlines()):
            parser.error('钥匙串中找不到对应的 Developer ID Application 证书与私钥')
    signature = ['codesign', '--force', '--options', 'runtime', '--sign', args.identity or '-',
                 '--timestamp' if args.identity else '--timestamp=none']
    # 统一由下方脚本签名。未放入辅助程序之前，不应让 Tauri 提前上传不完整的包。
    env = {k: v for k, v in os.environ.items() if not k.startswith('APPLE_')}
    subprocess.run(['cargo', 'tauri', 'build', '--bundles', 'app', '--features', 'signed-helpers',
                    '--ci', '--', '--locked'], check=True, cwd=ROOT, env=env)
    app = BUNDLE / 'macos' / f'{NAME}.app'
    helpers = app / 'Contents/Helpers'
    helpers.mkdir(exist_ok=True)
    cores = ROOT / 'resources/cores'
    manifest = json.loads((cores / 'manifest.json').read_text())
    if {e['name'] for e in manifest['cores']} != {'mihomo', 'xray'} or manifest['target'] != 'darwin-arm64':
        raise SystemExit('内核清单不匹配')
    for entry in manifest['cores']:
        name = entry['name']
        binary = gzip.decompress((cores / f'{name}.gz').read_bytes())
        if hashlib.sha256(binary).hexdigest() != entry['sha256']:
            raise SystemExit(f'{name} 内容与内核清单不符')
        path = helpers / name
        path.write_bytes(binary)
        path.chmod(0o755)
        run('lipo', '-verify_arch', 'arm64', path)
        # 先验原始内容，再签辅助程序，最后签主应用。重新签名后文件摘要会改变。
        run(*signature, path)
        run(path, '-v' if name == 'mihomo' else 'version')
    run(*signature, app)
    run('codesign', '--verify', '--deep', '--strict', '--verbose=2', app)
    directory = BUNDLE / 'dmg'
    directory.mkdir(exist_ok=True)
    suffix = '' if args.identity else '_adhoc'
    output = directory / f'Yunlume-Proxy_{VERSION}_arm64{suffix}.dmg'
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        stage = Path(tmp) / 'install'
        stage.mkdir()
        run('ditto', app, stage / app.name)
        (stage / 'Applications').symlink_to('/Applications')
        dmg = Path(tmp) / output.name
        run('hdiutil', 'create', '-fs', 'HFS+', '-format', 'UDZO', '-volname', NAME, '-srcfolder', stage, dmg)
        if args.identity:
            run('codesign', '--force', '--timestamp', '--sign', args.identity, dmg)
            result = subprocess.check_output(['xcrun', 'notarytool', 'submit', dmg, '--keychain-profile',
                                              args.profile, '--wait', '--output-format', 'json'])
            submission = json.loads(result)
            if submission.get('status') != 'Accepted':
                raise SystemExit(f"公证未通过，请检查提交 {submission.get('id')} 的日志")
            run('xcrun', 'stapler', 'staple', dmg)
            run('xcrun', 'stapler', 'validate', dmg)
            run('spctl', '-a', '-t', 'open', '--context', 'context:primary-signature', '-v', dmg)
        run('hdiutil', 'verify', dmg)
        # 保留之前验证通过的文件，直到新镜像已生成并通过全部必需检查。
        dmg.replace(output)
    checksum = hashlib.sha256(output.read_bytes()).hexdigest()
    output.with_suffix('.dmg.sha256').write_text(f'{checksum}  {output.name}\n')
    print(output, checksum)


if __name__ == '__main__':
    main()
