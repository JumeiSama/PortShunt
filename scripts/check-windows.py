"""Tauri 为 NSIS 包改写安装格式标记。只允许这一处变化，其他字节必须完全相同。"""
from pathlib import Path
import sys

installed, compiled = [Path(arg).read_bytes() for arg in sys.argv[1:]]
marker = b'__TAURI_BUNDLE_TYPE_VAR_UNK'
expected = compiled.replace(marker, b'__TAURI_BUNDLE_TYPE_VAR_NSS', 1)
if len(installed) < 30_000_000 or installed != expected:
    raise RuntimeError('Installed executable does not match the build with its NSIS marker')
print('Verified complete installed executable including embedded engines')
