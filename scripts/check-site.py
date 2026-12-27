"""检查官网抓取入口、语言映射与静态链接。--live 还会核对上线后的页面和资源。"""
import argparse
import hashlib
import json
import re
import struct
import subprocess
import sys
import time
from datetime import date
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urljoin, urlsplit
from urllib.request import urlopen
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[1] / 'docs'
BASE = 'https://' + (ROOT / 'CNAME').read_text(encoding='utf-8').strip() + '/'


class Page(HTMLParser):
    def __init__(self, html):
        super().__init__()
        self.tags = []
        self.title = ''
        self.structured_data = {}
        self._capture = None
        self.feed(html)
        self.close()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        self.tags.append((tag, attrs))
        if tag == 'title' or (tag == 'script' and attrs.get('type') == 'application/ld+json'):
            self._capture = tag
            self._chunks = []

    def handle_data(self, data):
        if self._capture:
            self._chunks.append(data)

    def handle_endtag(self, tag):
        # 按类型取结构化数据，避免调整 WebSite、软件信息的排列顺序时误读版本号。
        if self._capture == tag:
            value = ''.join(self._chunks).strip()
            if tag == 'title':
                self.title = value
            else:
                entry = json.loads(value)
                self.structured_data[entry['@type']] = entry
            self._capture = None

    def tags_for(self, tag, **filters):
        return [a for name, a in self.tags if name == tag and all(a.get(k) == v for k, v in filters.items())]


def check(live, release_tag=None):
    # 客户端主分支有时已开始构建下一版。仅在明确传入已发布标签时读该版源码；
    # 默认仍以工作区为准，保证同版 UI 改动和过期截图会触发检查失败。
    def source(path):
        if release_tag:
            return subprocess.check_output(['git', 'show', f'refs/tags/{release_tag}:{path}'], cwd=ROOT.parent)
        return (ROOT.parent / path).read_bytes()

    # 按 url 逐项检查，而不是把 loc、lastmod 分开计数。这能发现同一页重复标日期、另一页漏标的情况。
    # 日期由编辑按实际内容变更填写。检出仓库和重发静态资源都会改变文件时间，不能用它冒充内容更新。
    # 先生成到内存再比较，避免手改发布目录，或者源文件更新却漏发其中一种语言。
    subprocess.run([sys.executable, 'scripts/build-site.py'], cwd=ROOT.parent, check=True)
    sitemap = ElementTree.parse(ROOT / 'sitemap.xml').getroot()
    ns = '{http://www.sitemaps.org/schemas/sitemap/0.9}'
    assert sitemap.tag == ns + 'urlset'
    urls, modified = [], {}
    for entry in sitemap.findall(ns + 'url'):
        loc, = entry.findall(ns + 'loc')
        changed, = entry.findall(ns + 'lastmod')
        day = date.fromisoformat(changed.text)
        assert changed.text == day.isoformat() and day <= date.today(), (loc.text, changed.text)
        urls.append(loc.text)
        modified[loc.text] = changed.text
    assert all(u.startswith(BASE) and u.endswith('/') for u in urls)
    assert len(set(urls)) == len(urls), '站点地图中存在重复网址'
    assert set(urls) == {BASE + str(p.relative_to(ROOT))[:-10] for p in ROOT.rglob('index.html')}
    robots = (ROOT / 'robots.txt').read_text(encoding='utf-8')
    assert 'Sitemap: ' + BASE + 'sitemap.xml' in robots and 'Allow: /' in robots and 'Disallow:' not in robots
    pages = {url: Page((ROOT / url[len(BASE):] / 'index.html').read_text(encoding='utf-8')) for url in urls}
    files = {'sitemap.xml', 'robots.txt'}
    titles, descriptions = set(), set()
    links = {url: set() for url in urls}
    for url, page in pages.items():
        assert len(page.tags_for('h1')) == len(page.tags_for('title')) == 1, url
        assert page.title and page.title not in titles, url
        titles.add(page.title)
        description, = page.tags_for('meta', name='description')
        assert description['content'] and description['content'] not in descriptions, url
        descriptions.add(description['content'])
        # 公开页面应能直接被索引。迁站跳转只存在于旧站，不应跟随资源发布进新站。
        assert not page.tags_for('meta', **{'http-equiv': 'refresh'}), url
        for tag in page.tags_for('meta', name='robots') + page.tags_for('meta', name='googlebot'):
            assert not {'none', 'noindex', 'nofollow'}.intersection(tag['content'].lower().replace(',', ' ').split()), url
        assert [a['href'] for a in page.tags_for('link', rel='canonical')] == [url], url
        assert page.tags_for('meta', property='og:url')[0]['content'] == url
        for prop in ['og:title', 'og:description', 'og:site_name', 'og:image:alt']:
            assert page.tags_for('meta', property=prop)[0]['content'], (url, prop)
        image = page.tags_for('meta', property='og:image')[0]['content']
        assert image.startswith(BASE + 'assets/') and (ROOT / urlsplit(image).path[1:]).is_file(), image
        files.add(urlsplit(image).path[1:])
        # 每一对语言地址都要双向对应且自指规范网址，不能把英文指南统一指回英文首页。
        path = url[len(BASE):]
        en = path.startswith('en/')
        slug = path.removeprefix('en/')
        language = 'en' if en else 'zh-CN'
        homepage = BASE + ('en/' if en else '')
        assert page.tags_for('html') == [{'lang': language}], url
        alternates = page.tags_for('link', rel='alternate')
        # 中文指南没有地域限定。让通用中文和 zh-CN 同时指向本篇简体中文内容，
        # 便于其他地区的中文读者找到同一教程，并保留原有语言映射和规范网址。
        targets = {'zh': BASE + slug, 'zh-CN': BASE + slug, 'en': BASE + 'en/' + slug,
                   'x-default': BASE + slug}
        # 比对数量才能发现同一种语言被重复输出，直接转换成字典会掩盖重复的键。
        assert len(alternates) == len(targets), url
        assert {a['hreflang']: a['href'] for a in alternates} == targets, url
        switches = page.tags_for('a', **{'class': 'language'})
        assert len(switches) == 2 and all(a['hreflang'] == a['lang'] == ('zh-CN' if en else 'en') and
            urljoin(url, a['href']) == BASE + ('' if en else 'en/') + slug for a in switches), url
        assert page.tags_for('meta', property='og:title')[0]['content'] == page.title
        assert page.tags_for('meta', property='og:description')[0]['content'] == description['content']
        assert page.tags_for('meta', property='og:locale')[0]['content'] == ('en_US' if en else 'zh_CN')
        assert page.tags_for('meta', name='twitter:card')[0]['content'] == 'summary_large_image'
        assert all(len(page.tags_for(t)) == 1 for t in ('main', 'header', 'footer')), url
        if not slug:
            assert not page.tags_for('a', **{'aria-current': 'page'}), url
            assert not any('data-image' in b for b in page.tags_for('button')), url
            assert not any(a.get('src', '').split('?')[0].endswith('.png') for a in page.tags_for('img')), url
            assert [a['data-port'] for a in page.tags_for('button') if 'data-port' in a] == ['20001', '20002', '7890'], url
            intro = page.structured_data['WebPage']
            assert (intro['url'], intro['name'], intro['inLanguage']) == (url, page.title, language), url
        else:
            crumbs = page.structured_data['BreadcrumbList']['itemListElement']
            assert [(c['position'], c['item']) for c in crumbs] == [(1, homepage), (2, url)], url
            detail = page.structured_data['WebPage' if slug == 'preview/' else 'TechArticle']
            assert (detail['url'], detail['headline'], detail['inLanguage']) == (url, page.title, language), url
            assert detail['description'] == description['content'] and detail['dateModified'] == modified[url], url
            assert detail['image'] == image and detail['about']['@id'] == BASE + '#app', url
            current, = page.tags_for('a', **{'aria-current': 'page'})
            assert urljoin(url, current['href']) == url, url
        share = 'assets/' + ('en-' if en else '') + 'share.png'
        png = (ROOT / share).read_bytes()
        assert image == BASE + share + '?v=' + hashlib.sha256(png).hexdigest()[:10], url
        assert png.startswith(b'\x89PNG\r\n\x1a\n') and struct.unpack('>II', png[16:24]) == (1200, 630)
        for dimension, length in [('width', '1200'), ('height', '630')]:
            assert page.tags_for('meta', property='og:image:' + dimension)[0]['content'] == length
        ids = [a['id'] for _, a in page.tags if 'id' in a]
        assert len(ids) == len(set(ids)), f'网页上有重复的锚点 {url}'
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
                    if tag == 'a' and attr == 'href':
                        links[url].add(BASE + parts.path[1:])
                    assert not parts.fragment or any(a.get('id') == parts.fragment for _, a in dest.tags), target
                else:
                    assert (ROOT / parts.path[1:]).is_file(), target
                    files.add(parts.path[1:])
        files.add(url[len(BASE):])
    # 只沿真实链接遍历，不能把 canonical、语言声明或站点地图误算为用户可点击的入口。
    reachable = {BASE}
    pending = [BASE]
    while pending:
        for dest in links[pending.pop()] - reachable:
            reachable.add(dest)
            pending.append(dest)
    assert reachable == set(urls), f'从首页无法访问 {set(urls) - reachable}'
    # 预览切换时才请求的图片和 CSS 背景不在初始 HTML 中。也检查这些资源，防止部署混入旧图。
    captures = json.loads((ROOT / 'assets/screenshots.json').read_text(encoding='utf-8'))
    if release_tag:
        assert release_tag == 'v' + captures['version'], release_tag
    for path, digest in captures['frontend'].items():
        assert hashlib.sha256(source(path)).hexdigest() == digest, path
    for name, digest in captures['images'].items():
        assert hashlib.sha256((ROOT / 'assets' / name).read_bytes()).hexdigest() == digest, name
        files.add('assets/' + name)
    # 还要核对兼容旧链接的托盘图标等静态资源，不会访问未在仓库中发布的路径。
    files.update(str(path.relative_to(ROOT).as_posix()) for path in (ROOT / 'assets').iterdir() if path.is_file())
    assert len(pages[BASE].tags_for('meta', name='google-site-verification')) == 1
    # 每个预览按钮和正文图片链接都要有真实的成对资源。只检测初始 HTML 的 img
    # 会漏掉切换后的端口表格与指南内的原图，也无法避免把纯黑主题混入功能导航。
    for url, page in pages.items():
        gallery = [b['data-image'] for b in page.tags_for('button') if 'data-image' in b]
        images = [Path(urlsplit(a['href']).path).stem.removesuffix('-dark')
                  for a in page.tags_for('a') if '.png' in a.get('href', '')]
        assert len(gallery) == len(set(gallery)), url
        assert bool(gallery) == (url in {BASE + 'preview/', BASE + 'en/preview/'}), url
        assert all(k.startswith('en-') == url.startswith(BASE + 'en/') for k in images + gallery), url
        assert {b['data-mode'] for b in page.tags_for('button') if 'data-mode' in b} == {'system', 'light', 'dark'}, url
        for key in set(gallery + images):
            assert key != 'dashboard-black', url
            assert {key + '.png', key + '-dark.png'} <= captures['images'].keys(), (url, key)
    assert all((ROOT / f).exists() for f in files)

    # 校验 JSON-LD 可解析并与当前安装包版本一致，不依赖脚本执行后补写。
    site = pages[BASE].structured_data['WebSite']
    app = pages[BASE].structured_data['SoftwareApplication']
    assert site['url'] == app['url'] == BASE and site['name'] == app['name'] == 'PortShunt'
    assert app['sameAs'] == 'https://github.com/JumeiSama/PortShunt'
    assert app['softwareVersion'] == json.loads(source('tauri.conf.json'))['version']
    assert captures['version'] == app['softwareVersion']
    # 两份介绍指向同一份双语桌面程序，截图和分享封面则必须使用当前页面的语言。
    english = pages[BASE + 'en/']
    intro = english.structured_data['WebPage']
    assert intro['url'] == BASE + 'en/' and intro['inLanguage'] == 'en' and intro['name'] == english.title
    assert intro['isPartOf']['@id'] == site['@id'] and intro['mainEntity']['@id'] == app['@id']
    localized = english.structured_data['SoftwareApplication']
    assert 'alternateName' not in app and 'alternateName' not in localized
    for key in ('@id', 'name', 'url', 'sameAs', 'inLanguage', 'license', 'applicationCategory',
                'operatingSystem', 'softwareVersion', 'downloadUrl', 'offers'):
        assert localized[key] == app[key], f'中英文软件信息不一致 {key}'
    assert app['downloadUrl'] == app['sameAs'] + '/releases/tag/v' + captures['version']
    assert set(app['inLanguage']) == {'zh-CN', 'en'}
    targets = {
        'Windows x64': 'windows_x64_setup.exe', 'Windows ARM64': 'windows_arm64_setup.exe',
        'macOS arm64': 'arm64_adhoc.dmg',
        'Linux amd64': 'linux_amd64.deb', 'Linux arm64': 'linux_arm64.deb',
    }
    assert sorted(app['operatingSystem']) == sorted(targets)
    version = captures['version']
    expected = {app['sameAs'] + f'/releases/download/v{version}/PortShunt_{version}_' + suffix
                for suffix in targets.values()}
    # 两套 README 也提供直接下载，防止某次发版只刷新了一种语言或某个平台旧链接仍可点击。
    if not release_tag:
        for filename in ['README.md', 'README.en.md']:
            readme = (ROOT.parent / filename).read_text(encoding='utf-8')
            downloads = re.findall(r'\]\((https://github\.com/JumeiSama/PortShunt/releases/download/[^)]+)\)', readme)
            assert len(downloads) == len(expected) and set(downloads) == expected, (filename, downloads)
            for relative in re.findall(r'\]\(' + re.escape(BASE) + r'([^)]*)\)', readme):
                parts = urlsplit(relative)
                target = BASE + parts.path
                assert target in pages, (filename, target)
                assert not parts.fragment or any(a.get('id') == parts.fragment for _, a in pages[target].tags), relative
    zh_gallery = [b['data-image'] for b in pages[BASE + 'preview/'].tags_for('button') if 'data-image' in b]
    assert {'dashboard','system','connections','port-health','proxy-chain','ports'} <= set(zh_gallery)
    for url, prefix, meta in [(BASE, '', app), (BASE+'en/', 'en-', localized)]:
        page = pages[url]
        downloads = [a['href'] for a in page.tags_for('a') if '/releases/download/' in a.get('href','')]
        assert len(downloads) == len(expected) and set(downloads) == expected, (url, downloads)
        preview = pages[url + 'preview/']
        gallery = [b['data-image'] for b in preview.tags_for('button') if 'data-image' in b]
        assert gallery == [prefix + key for key in zh_gallery], url
        assert meta['image'] == page.tags_for('meta', property='og:image')[0]['content']
        file = prefix + 'dashboard.png'
        assert file in captures['images'] and meta['screenshot'] == BASE + 'assets/' + file + '?v=' + version
        assert (BASE + ('en/' if prefix else '') + 'preview/') in links[url]
    if live:
        from concurrent.futures import ThreadPoolExecutor

        def verify_file(path):
            local = ROOT / path
            if local.is_dir():
                local = local / 'index.html'
            # 单个资源的短时连接失败可重试。内容不同直接失败，防止把过期页面当作新部署通过。
            expected = local.read_bytes()
            uri = BASE + path + '?verify=' + hashlib.sha256(expected).hexdigest()[:12]
            for attempt in range(3):
                try:
                    with urlopen(uri, timeout=30) as response:
                        assert response.status == 200 and response.read() == expected, path
                    return
                except OSError:
                    if attempt == 2:
                        raise
                    time.sleep(attempt + 1)

        # 仅并发读取同一站点的自有文件，逐个比对内容以发现 CDN 上新旧版本混用。
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(verify_file, sorted(files)))
    print(f'{len(pages)} pages, {len(files)} files including HTML, live={live}: OK')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--live', action='store_true')
    parser.add_argument('--release-tag', help='指定与官网一致的正式发行标签，例如 v1.0.0')
    args = parser.parse_args()
    check(args.live, args.release_tag)
