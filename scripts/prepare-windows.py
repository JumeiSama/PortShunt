"""仅在构建时下载固定版本。校验官方归档，再将校验后的两个 EXE 嵌进 Windows 程序。"""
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
    ('mihomo','MetaCubeX/mihomo','v1.19.34','mihomo-windows-amd64-v1-v1.19.34.zip','703e325bfeee582f874b06d054eaae55ab7c194645d1835411685aafa85da5ea'),
    ('xray','XTLS/Xray-core','v26.11.9','Xray-windows-64.zip','1262522266337b824f07beb8e1375786b437683b3890105469088f8e17e0a69d'),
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
