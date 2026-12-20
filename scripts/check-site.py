"""检查官网抓取入口、语言映射与静态链接。--live 还会核对上线后的页面和资源。"""
import argparse
import hashlib
import json
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urljoin, urlsplit
from urllib.request import urlopen
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[1] / 'docs'
BASE = 'https://' + (ROOT / 'CNAME').read_text().strip() + '/'


class Page(HTMLParser):
    def __init__(self, html):
        super().__init__()
        self.tags = []
        self.feed(html)
        self.close()

    def handle_starttag(self, tag, attrs):
        self.tags.append((tag, dict(attrs)))

    def tags_for(self, tag, **filters):
        return [a for name, a in self.tags if name == tag and all(a.get(k) == v for k, v in filters.items())]


def check(live):
    # 用站点地图列出所有公开页面，避免只测首页而漏掉指南中的相对路径。
    urls = [e.text for e in ElementTree.parse(ROOT / 'sitemap.xml').iterfind('.//{*}loc')]
    assert all(u.startswith(BASE) and u.endswith('/') for u in urls)
    assert set(urls) == {BASE + str(p.relative_to(ROOT))[:-10] for p in ROOT.rglob('index.html')}
    assert 'Sitemap: ' + BASE + 'sitemap.xml' in (ROOT / 'robots.txt').read_text()
    pages = {url: Page((ROOT / url[len(BASE):] / 'index.html').read_text()) for url in urls}
    files = {'sitemap.xml', 'robots.txt'}
    for url, page in pages.items():
        assert len(page.tags_for('h1')) == len(page.tags_for('title')) == 1, url
        assert page.tags_for('meta', name='description')[0]['content'], url
        assert [a['href'] for a in page.tags_for('link', rel='canonical')] == [url], url
        assert page.tags_for('meta', property='og:url')[0]['content'] == url
        if url in (BASE, BASE + 'en/'):
            assert {a['hreflang']: a['href'] for a in page.tags_for('link', rel='alternate')} == {
                'zh-CN': BASE, 'en': BASE+'en/', 'x-default': BASE}
        for tag, attrs in page.tags:
            for attr in ['src', 'href', 'srcset']:
                if attr not in attrs:
                    continue
                target = urljoin(url, attrs[attr])
                if not target.startswith(BASE):
                    continue
                parts = urlsplit(target)
                if parts.path.endswith('/'):
                    dest = pages[BASE + parts.path[1:]]
                    assert not parts.fragment or any(a.get('id') == parts.fragment for _, a in dest.tags), target
                else:
                    assert (ROOT / parts.path[1:]).is_file(), target
                    files.add(parts.path[1:])
        files.add(url[len(BASE):])
    # 预览切换时才请求的图片和 CSS 背景不在初始 HTML 中。也检查这些资源，防止部署混入旧图。
    captures = json.loads((ROOT / 'assets/screenshots.json').read_text())
    for path, digest in captures['frontend'].items():
        assert hashlib.sha256((ROOT.parent / path).read_bytes()).hexdigest() == digest, path
    for name, digest in captures['images'].items():
        assert hashlib.sha256((ROOT / 'assets' / name).read_bytes()).hexdigest() == digest, name
        files.add('assets/' + name)
    files.update({'assets/screenshots.json', 'assets/streams.svg', 'assets/glass-licenses.txt'})
    # 校验 JSON-LD 可解析并与当前安装包版本一致，不依赖脚本执行后补写。
    html = (ROOT / 'index.html').read_text()
    app = json.loads(html.split('<script type="application/ld+json">', 1)[1].split('</script>', 1)[0])
    assert app['softwareVersion'] == json.loads((ROOT.parent / 'tauri.conf.json').read_text())['version']
    assert captures['version'] == app['softwareVersion']
    for url in [BASE, BASE+'en/']:
        downloads = [a['href'] for a in pages[url].tags_for('a') if '/releases/download/' in a.get('href','')]
        version = captures['version']
        assert len(downloads) == 2 and all(f'/v{version}/PortShunt_{version}_' in u for u in downloads)
    if live:
        for path in sorted(files):
            local = ROOT / path
            if local.is_dir():
                local = local / 'index.html'
            with urlopen(BASE + path + '?verify=' + hashlib.sha256(local.read_bytes()).hexdigest()[:12], timeout=30) as response:
                assert response.status == 200 and response.read() == local.read_bytes(), path
    print(f'{len(pages)} pages, {len(files)} resources, live={live}: OK')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--live', action='store_true')
    check(parser.parse_args().live)
