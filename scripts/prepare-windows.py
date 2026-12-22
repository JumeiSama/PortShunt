"""仅在构建时下载固定版本。校验官方归档，再将校验后的单个 EXE 嵌进 Windows 程序。"""
import gzip
import hashlib
import io
import json
from pathlib import Path
from urllib.request import urlopen
from zipfile import ZipFile

out = Path(__file__).resolve().parents[1] / 'resources/cores/windows-amd64'
out.mkdir(exist_ok=True)
manifest = {'target': 'windows-amd64', 'cores': []}
for name, repo, version, archive, checksum in [
    ('mihomo','MetaCubeX/mihomo','v1.19.35','mihomo-windows-amd64-v1-v1.19.35.zip','41c6bb95874d4975a4438e7afbebbb148cfc3167bf81d421a7243ceb9a338962'),
]:
    url = f'https://github.com/{repo}/releases/download/{version}/{archive}'
    with urlopen(url, timeout=120) as response:
        blob = response.read()
    if hashlib.sha256(blob).hexdigest() != checksum:
        raise RuntimeError(f'{archive} 校验失败，取消打包')
    with ZipFile(io.BytesIO(blob)) as source:
        [exe] = [path for path in source.namelist() if Path(path).name.lower().startswith(name) and path.lower().endswith('.exe')]
        data = source.read(exe)
    if not data.startswith(b'MZ'):
        raise RuntimeError(f'{name} 不是 Windows 程序')
    (out / f'{name}.gz').write_bytes(gzip.compress(data, compresslevel=6, mtime=0))
    manifest['cores'].append(dict(name=name,version=version,sha256=hashlib.sha256(data).hexdigest()))
(out / 'manifest.json').write_text(json.dumps(manifest,indent=2), encoding='utf8')
