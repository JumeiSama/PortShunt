#!/usr/bin/env python3
"""按目标架构准备唯一的 mihomo。固定上游归档的 SHA-256，再校验可执行文件头。"""
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path
import platform
import struct
import time
from urllib.request import urlopen
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
PINS = json.loads((ROOT / 'scripts/cores.json').read_text())


def native():
    system = platform.system().lower()
    arch = {'x86_64': 'amd64', 'aarch64': 'arm64'}.get(platform.machine().lower(), platform.machine().lower())
    return f'{system}-{arch}'


def prepare(target, local):
    name, expected = PINS['targets'][target]
    version = PINS['version']
    url = f'https://github.com/MetaCubeX/mihomo/releases/download/{version}/{name}'
    if local:
        blob = local.read_bytes()
    else:
        for attempt in range(4):
            try:
                with urlopen(url, timeout=120) as response:
                    blob = response.read(80 * 1024 * 1024)
                break
            except OSError:
                if attempt == 3:
                    raise
                time.sleep(2 ** attempt)
    if hashlib.sha256(blob).hexdigest() != expected:
        raise RuntimeError(f'{name} 与已审核归档不符')
    system, arch = target.split('-')
    arm = arch == 'arm64'
    # 仅读取一个归档成员，不解包不受信任的路径。保留上游 Unix gzip 字节，方便复现。
    if system == 'windows':
        with ZipFile(io.BytesIO(blob)) as source:
            [exe] = [n for n in source.namelist() if Path(n).name.lower().startswith('mihomo') and n.lower().endswith('.exe')]
            data = source.read(exe)
        offset, = struct.unpack_from('<I', data, 60)
        machine, = struct.unpack_from('<H', data, offset + 4)
        valid = data.startswith(b'MZ') and data[offset:offset+4] == b'PE\0\0' and machine == (0xaa64 if arm else 0x8664)
        blob = gzip.compress(data, compresslevel=6, mtime=0)
    else:
        data = gzip.decompress(blob)
        if system == 'darwin':
            magic, machine = struct.unpack_from('<II', data)
            valid = arm and magic == 0xfeedfacf and machine == 0x100000c
        else:
            machine, = struct.unpack_from('<H', data, 18)
            valid = data.startswith(b'\x7fELF\x02') and machine == (183 if arm else 62)
    if not valid:
        raise RuntimeError(f'{name} 可执行文件架构不符')
    out = ROOT / 'resources/cores'
    manifest = dict(target=target, cores=[dict(name='mihomo', version=version, sha256=hashlib.sha256(data).hexdigest())])
    if target == 'darwin-arm64':
        # 原生 Mac 开发可以离线构建。这里核对仓库中的内核，不静默改动受版本控制的二进制。
        if manifest != json.loads((out / 'manifest.json').read_text()) or gzip.decompress((out / 'mihomo.gz').read_bytes()) != data:
            raise RuntimeError('仓库内核与固定版本不符')
    else:
        out /= target
        out.mkdir(exist_ok=True)
        (out / 'mihomo.gz').write_bytes(blob)
        (out / 'manifest.json').write_text(json.dumps(manifest,indent=2) + '\n', encoding='utf8')
    print(target, version, manifest['cores'][0]['sha256'])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('target', nargs='?', default=native(), choices=PINS['targets'].keys())
    parser.add_argument('--archive', type=Path, help='使用同样校验的本地归档')
    args = parser.parse_args()
    # argparse 对省略的可选位置参数不会总是校验 choices，默认宿主也要受发布列表约束。
    if args.target not in PINS['targets']:
        parser.error(f'不支持的目标 {args.target}，macOS 仅支持 Apple Silicon (arm64)')
    prepare(args.target, args.archive)
