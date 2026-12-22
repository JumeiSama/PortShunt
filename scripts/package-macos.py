#!/usr/bin/env python3
"""在原生 Apple Silicon 或 Intel Mac 上构建安装包，或使用钥匙串中的 Developer ID 完成公证。"""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import plistlib
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BUNDLE = ROOT / 'target/release/bundle'
CONFIG = json.loads((ROOT / 'tauri.conf.json').read_text())
NAME = CONFIG['productName']
VERSION = CONFIG['version']


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)


def verify_arch(binary, expected):
    # Xcode 的不同版本对 -verify_arch 后续参数的解析顺序不同，可能把绝对路径
    # 当成第二个架构名。直接核对 Mach-O 的全部切片，防止打出混入其他架构的单架构包。
    slices = subprocess.check_output(['lipo', '-archs', binary], text=True).split()
    if slices != [expected]:
        raise RuntimeError(f'{binary.name} 需要 {expected}，实际架构为 {slices}')


def compile_icons(output):
    # Icon Composer 的光影烘焙依赖图形设备。在有 Metal 的开发机生成一次，
    # CI 各架构复用完全相同的资源，保留旧系统 icns 与新系统的各外观图层。
    output.mkdir(parents=True, exist_ok=True)
    run('xcrun', 'actool', '--compile', output, '--platform', 'macosx',
        '--minimum-deployment-target', '11.0', '--app-icon', NAME,
        '--output-partial-info-plist', output / 'Icon.plist', ROOT / 'icons/PortShunt.icon')


def icon_manifest(prepared):
    # 同时校验源文件和编译产物。改动任何一层或换了图标都必须重新生成，避免陈旧资源混入包。
    icons = ROOT / 'icons/PortShunt.icon'
    source = {p.relative_to(icons).as_posix(): p for p in sorted(icons.rglob('*'))
              if p.is_file() and not p.name.startswith('.')}
    built = {name: prepared / name for name in ('Assets.car', 'PortShunt.icns', 'Icon.plist')}
    return {name: hashlib.sha256(path.read_bytes()).hexdigest() for name, path in {**source, **built}.items()}


def package_update(app, archive):
    # macOS 的 tar 默认会为扩展属性生成 AppleDouble 文件。Tauri 解压时会去掉首层路径，
    # 根目录的 ._PortShunt.app 就会被当成普通文件写到临时目录本身，导致整个更新失败。
    # 同时排除磁盘上已有的 ._*，只对本次归档禁用元数据，保留原应用的权限和签名。
    with tempfile.TemporaryDirectory(dir=archive.parent) as tmp:
        candidate = Path(tmp) / archive.name
        run('/usr/bin/tar', '--no-mac-metadata', '--no-xattrs', '--exclude=._*',
            '-czf', candidate, '-C', app.parent, app.name)
        # 用独立的读取器检查真实条目，防止系统 tar 隐藏元数据。通过校验后才替换旧包。
        with tarfile.open(candidate, 'r:gz') as package:
            if not package.getmember(app.name).isdir():
                raise ValueError('更新包的顶层必须是应用目录')
            for entry in package:
                parts = Path(entry.name).parts
                if (not parts or parts[0] != app.name or '..' in parts
                        or any(part.startswith('._') for part in parts)):
                    raise ValueError(f'更新包包含异常路径：{entry.name}')
        candidate.replace(archive)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--identity', help='Developer ID Application 证书名称或 SHA-1')
    parser.add_argument('--profile', help='notarytool 在钥匙串中保存的配置名')
    parser.add_argument('--compile-icons', action='store_true', help='仅重新生成分层图标和校验清单')
    args = parser.parse_args()
    prepared = ROOT / 'icons/macos'
    sums = prepared / 'sha256.json'
    if args.compile_icons:
        compile_icons(prepared)
        sums.write_text(json.dumps(icon_manifest(prepared), indent=2) + '\n')
        return
    if bool(args.identity) != bool(args.profile):
        parser.error('正式打包需同时指定 --identity 和 --profile')
    arch = platform.machine()
    if platform.system() != 'Darwin' or arch not in ('arm64','x86_64'):
        parser.error('仅在原生 macOS 上构建')
    target = 'darwin-arm64' if arch == 'arm64' else 'darwin-amd64'
    updater_arch = 'aarch64' if arch == 'arm64' else arch
    if args.identity:
        identities = subprocess.check_output(['security', 'find-identity', '-p', 'codesigning', '-v'], text=True)
        if not any(args.identity in line and 'Developer ID Application:' in line for line in identities.splitlines()):
            parser.error('钥匙串中找不到对应的 Developer ID Application 证书与私钥')
    signature = ['codesign', '--force', '--options', 'runtime', '--sign', args.identity or '-',
                 '--timestamp' if args.identity else '--timestamp=none']
    # 统一由下方脚本签名。未放入辅助程序之前，不应让 Tauri 提前上传不完整的包。
    env = {k: v for k, v in os.environ.items() if not k.startswith('APPLE_')}
    cli = ['npx','--yes','@tauri-apps/cli@2.13.1'] if os.environ.get("GITHUB_ACTIONS") else ['cargo','tauri']
    subprocess.run([*cli, 'build', '--bundles', 'app', '--features', 'signed-helpers',
                    '--ci', '--', '--locked'], check=True, cwd=ROOT, env=env)
    app = BUNDLE / 'macos' / f'{NAME}.app'
    # 将分层图标与旧系统回退图标一起写入资源目录。签名必须在资源和 Info.plist 最终确定后完成。
    if icon_manifest(prepared) != json.loads(sums.read_text()):
        raise ValueError("请在装有 Xcode 的 Mac 上运行 python3 scripts/package-macos.py --compile-icons")
    for name in ('Assets.car', 'PortShunt.icns'):
        shutil.copyfile(prepared / name, app / 'Contents/Resources' / name)
    info = app / 'Contents/Info.plist'
    merged = plistlib.loads(info.read_bytes())
    merged.update(plistlib.loads((prepared / 'Icon.plist').read_bytes()))
    if not any('portshunt' in x.get('CFBundleURLSchemes', []) for x in merged.get('CFBundleURLTypes', [])):
        raise ValueError("安装包未注册 portshunt:// 导入协议")
    info.write_bytes(plistlib.dumps(merged))
    helpers = app / 'Contents/Helpers'
    helpers.mkdir(exist_ok=True)
    cores = ROOT / 'resources/cores'
    if arch == 'x86_64':
        cores /= target
    manifest = json.loads((cores / 'manifest.json').read_text())
    if {e['name'] for e in manifest['cores']} != {'mihomo'} or manifest['target'] != target:
        raise SystemExit('内核清单不匹配')
    for entry in manifest['cores']:
        name = entry['name']
        binary = gzip.decompress((cores / f'{name}.gz').read_bytes())
        if hashlib.sha256(binary).hexdigest() != entry['sha256']:
            raise SystemExit(f'{name} 内容与内核清单不符')
        path = helpers / name
        path.write_bytes(binary)
        path.chmod(0o755)
        verify_arch(path, arch)
        # 先验原始内容，再签辅助程序，最后签主应用。重新签名后文件摘要会改变。
        run(*signature, path)
        run(path, '-v')
    verify_arch(app / 'Contents/MacOS' / merged['CFBundleExecutable'], arch)
    if {p.name for p in helpers.iterdir()} != {'mihomo'}:
        raise SystemExit('辅助程序目录包含额外内核或残留文件，拒绝打包')
    directory = BUNDLE / 'dmg'
    directory.mkdir(exist_ok=True)
    suffix = '' if args.identity else '_adhoc'
    output = directory / f'PortShunt_{VERSION}_{arch}{suffix}.dmg'
    # 同步文件夹可能给 .app 自动添加 FinderInfo，导致 codesign 拒绝签名。
    # 在系统临时目录生成干净副本，直接校验将装入镜像的内容，不清除项目目录的文件属性。
    with tempfile.TemporaryDirectory() as stage_dir, tempfile.TemporaryDirectory(dir=directory) as tmp:
        stage = Path(stage_dir)
        staged_app = stage / app.name
        run('ditto', '--norsrc', '--noextattr', app, staged_app)
        run(*signature, staged_app)
        run('codesign', '--verify', '--deep', '--strict', '--verbose=2', staged_app)
        # 不能使用 Tauri 提前生成的归档，因为其中尚未包含已签名的辅助程序。
        archive = directory / f'PortShunt_{VERSION}_{updater_arch}.app.tar.gz'
        package_update(staged_app, archive)
        # 同时保留已签名的本地 .app，便于开发者直接验证。镜像始终读取临时目录的副本。
        run('ditto', staged_app, app)
        # ditto 合并目录时不会移除目标已有的 FinderInfo。只清理刚构建的应用包根目录。
        if 'com.apple.FinderInfo' in subprocess.check_output(['xattr', app], text=True).splitlines():
            run('xattr', '-d', 'com.apple.FinderInfo', app)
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
    for asset in (output, archive):
        checksum = hashlib.sha256(asset.read_bytes()).hexdigest()
        asset.with_name(asset.name + '.sha256').write_text(f'{checksum}  {asset.name}\n')
        print(asset, checksum)


if __name__ == '__main__':
    main()
