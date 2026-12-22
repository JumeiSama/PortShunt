"""Tauri 为 NSIS 包改写安装格式标记。只允许这一处变化，其他字节必须完全相同。"""
from pathlib import Path
import struct
import sys

installed, compiled = [Path(arg).read_bytes() for arg in sys.argv[1:]]
marker = b'__TAURI_BUNDLE_TYPE_VAR_UNK'
expected = compiled.replace(marker, b'__TAURI_BUNDLE_TYPE_VAR_NSS', 1)
if len(installed) < 30_000_000 or installed != expected:
    raise RuntimeError('Installed executable does not match the build with its NSIS marker')
print('Verified complete installed executable including embedded engines')

# 核对嵌入的 RT_ICON 数据，防止只更新安装器图标而应用程序仍使用旧缓存或默认资源。
ico = Path('icons/icon.ico').read_bytes()
count, = struct.unpack_from('<H', ico, 4)
sizes = []
for i in range(count):
    size, _, _, _, _, depth, length, offset = struct.unpack_from('<BBBBHHII', ico, 6 + 16 * i)
    image = ico[offset:offset+length]
    if depth != 32 or not image.startswith(b'\x89PNG') or image not in installed:
        raise RuntimeError(f'Installed executable is missing the {size or 256}px desktop icon')
    sizes.append(size or 256)
if not {16, 20, 24, 32, 40, 48, 64, 80, 96, 128, 256}.issubset(sizes):
    raise RuntimeError('Missing application icon sizes')
print('Verified installed icon resources:', sizes)
