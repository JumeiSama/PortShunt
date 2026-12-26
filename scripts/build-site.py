"""将两种语言的正文和同一份导航、软件信息生成到 GitHub Pages 的 docs 目录。"""
import argparse
import hashlib
import json
import re
from html import escape, unescape
from pathlib import Path
from textwrap import indent
from xml.etree import ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
PUBLIC = ROOT / 'docs'
SOURCE = ROOT / 'website'
BASE = 'https://' + (PUBLIC / 'CNAME').read_text(encoding='utf-8').strip() + '/'
REPO = 'https://github.com/JumeiSama/PortShunt'
PAGES = json.loads((SOURCE / 'pages.json').read_text(encoding='utf-8'))
# 官网只显示已公开的安装包。桌面开发分支可能提前递增版本，不能由 Cargo.toml 推断下载链接。
VERSION = json.loads((PUBLIC / 'assets/screenshots.json').read_text(encoding='utf-8'))['version']
LANG = {'zh': 'zh-CN', 'en': 'en'}
LOCALE = {'zh': 'zh_CN', 'en': 'en_US'}


def route(key, lang):
    return ('en/' if lang == 'en' else '') + ('' if key == 'home' else key + '/')


def digest(relative):
    # 查询参数按文件内容计算，避免缓存中的旧菜单脚本与新 HTML 不匹配。
    return hashlib.sha256((PUBLIC / relative).read_bytes()).hexdigest()[:10]


def structured(key, lang, title, description, image):
    """同一个产品使用稳定标识，指南的面包屑和首页则指向当前语言的真实地址。"""
    url = BASE + route(key, lang)
    site_id, app_id = BASE + '#website', BASE + '#app'
    if key == 'home':
        yield {'@type': 'WebSite', '@id': site_id, 'url': BASE, 'name': 'PortShunt',
               'alternateName': 'PortShunt 多端口代理', 'inLanguage': list(LANG.values())}
        yield {'@type': 'WebPage', '@id': url + '#page', 'url': url, 'name': title,
               'inLanguage': LANG[lang], 'isPartOf': {'@id': site_id}, 'mainEntity': {'@id': app_id}}
        # 软件本身和安装包免费。上游节点需用户自行提供，不虚构评分、评论或节点数量。
        yield {
            '@type': 'SoftwareApplication', '@id': app_id, 'name': 'PortShunt', 'url': BASE,
            'description': description, 'applicationCategory': 'UtilitiesApplication',
            'inLanguage': list(LANG.values()), 'sameAs': REPO, 'license': REPO + '/blob/main/LICENSE',
            'softwareVersion': VERSION, 'downloadUrl': REPO + '/releases/tag/v' + VERSION,
            'operatingSystem': ['Windows x64', 'Windows ARM64', 'macOS arm64', 'Linux amd64', 'Linux arm64'],
            'featureList': (['多端口代理', 'HTTP 和 SOCKS5', 'Clash 订阅', '系统代理与 TUN 分流', '端口健康检查']
                            if lang == 'zh' else ['Multiport proxy', 'HTTP and SOCKS5', 'Clash subscriptions',
                                                  'System proxy and TUN routing', 'Port health checks']),
            'image': image, 'screenshot': BASE + 'assets/' + ('en-' if lang == 'en' else '') + 'dashboard.png?v=' + VERSION,
            'offers': {'@type': 'Offer', 'price': '0', 'priceCurrency': 'USD'}
        }
    else:
        yield {'@type': 'BreadcrumbList', 'itemListElement': [
            {'@type': 'ListItem', 'position': 1, 'name': 'PortShunt', 'item': BASE + route('home', lang)},
            {'@type': 'ListItem', 'position': 2, 'name': PAGES[key][lang][0], 'item': url}
        ]}
        yield {'@type': 'WebPage' if key == 'preview' else 'TechArticle',
               '@id': url + '#page', 'url': url, 'name': title, 'headline': title, 'description': description,
               'inLanguage': LANG[lang], 'isPartOf': {'@id': site_id}, 'about': {'@id': app_id},
               'dateModified': PAGES[key]['modified'], 'image': image}


def expand(text, values):
    # 只展开固定名称的占位符。正文里的 YAML、命令示例和 SVG 花括号保持原样。
    return re.sub(r'\{\{([a-z_]+)\}\}', lambda match: values[match.group(1)], text)


def indent_html(markup, spaces):
    # 仅缩进普通 HTML 行。保留 pre 内每个空格，否则用户复制 YAML 后顶层键会变成子键。
    # 先提取原文再放回，指南和总模板的两层缩进都能安全复用。
    blocks = []
    def protect(match):
        blocks.append(match.group())
        return f'\0{len(blocks)-1}\0'
    protected = re.sub(r'<pre\b.*?</pre>', protect, markup, flags=re.S)
    return re.sub(r'\0(\d+)\0', lambda m: blocks[int(m[1])], indent(protected, spaces))


def guide(body, lang, label):
    """目录和正文引用同一标题，不再手写两套锚点。老指南保留自定义的短目录文字。"""
    if '<nav class="contents"' in body:
        return body
    lead, content = body.split('<h2 ', 1)
    content = '<h2 ' + content
    headings = re.findall(r'<h2 id="([\w-]+)">(.*?)</h2>', content, flags=re.S)
    assert headings and len(headings) == content.count('<h2 '), label
    toc = '本页目录' if lang == 'zh' else 'On this page'
    entries = '\n'.join(f'    <a href="#{slug}">{escape(unescape(re.sub("<[^>]+>", "", text)))}</a>'
                        for slug, text in headings)
    return f'''<div class="wrap reading">
  <div class="prose lead">
    <div class="kicker"><a href="../">PortShunt</a> / {escape(label)}</div>
{indent_html(lead.strip(), '    ')}
  </div>
  <nav class="contents" aria-label="{toc}">
    <strong>{toc}</strong>
{entries}
  </nav>
  <article class="prose">
{indent_html(content.strip(), '    ')}
  </article>
</div>'''


def render(key, lang):
    english = lang == 'en'
    other = 'zh' if english else 'en'
    label, title, description = PAGES[key][lang]
    path = route(key, lang)
    root = '../' * path.count('/')
    home = '' if key == 'home' else '../'
    # 采用相对链接，开发时挂在 /PortShunt/ 子目录和生产环境绑定域名时都可以访问。
    def link(slug):
        current = ' aria-current="page"' if key == slug else ''
        return f'<a href="{home}{slug}/"{current}>{escape(PAGES[slug][lang][0])}</a>'

    def source(name):
        return (SOURCE / lang / (name + '.html')).read_text(encoding='utf-8').strip()

    def word(zh, en):
        return en if english else zh

    content = source(key)
    if key == 'preview':
        # 图库从首页拆出后，原有的无脚本图片、缩放和主题链接仍使用相同的资源。
        content = '<div class="wrap kicker"><a href="../">PortShunt</a> / ' + escape(label) + '</div>\n' + content
    elif key != 'home':
        content = guide(content, lang, label)
    share = 'assets/' + ('en-' if english else '') + 'share.png'
    image = BASE + share + '?v=' + digest(share)
    data = '\n'.join('    <script type="application/ld+json">\n' +
                     indent(json.dumps({'@context': 'https://schema.org', **item},
                                       ensure_ascii=False, indent=2).replace('<', r'\u003c'), '      ') +
                     '\n    </script>' for item in structured(key, lang, title, description, image))
    modes = ''.join(f'<button data-mode="{name}"><svg class="icon" aria-hidden="true"><use href="{root}assets/icons.svg#{name}"/></svg>'
                    f'{text}<svg class="icon" aria-hidden="true"><use href="{root}assets/icons.svg#check"/></svg></button>'
                    for name, text in zip(('system', 'light', 'dark'),
                                          word(('跟随系统', '浅色', '深色'), ('System', 'Light', 'Dark'))))
    values = dict(
        lang=LANG[lang], title=escape(title), description=escape(description), root=root, home=home,
        brand_home=home or './', locale=LOCALE[lang], alt_locale=LOCALE[other], canonical=BASE + path,
        zh_url=BASE + route(key, 'zh'), en_url=BASE + route(key, 'en'), image=image,
        image_alt=word('PortShunt 多端口代理分流示意', 'PortShunt multiport proxy routing example'),
        og_type='website' if key in ('home', 'preview') else 'article', structured=data, repo=REPO,
        verification=('    <meta name="google-site-verification" content="XPx2f8XADNTlALhEVgmMiWzHKoRJBDTTPPwJSqIns1E" />\n'
                      if path == '' else ''),
        css=digest('site.css'), js=digest('site.js'), version=VERSION, asset_version=VERSION,
        switch_url=root + route(key, other) or './', switch_lang=LANG[other], language=word('EN', '中文'),
        language_name=word('English', '简体中文'), skip=word('跳到正文', 'Skip to content'), menu=word('菜单', 'Menu'),
        navigation=word('主导航', 'Main navigation'), features=word('功能', 'Features'), start=word('快速上手', 'Get started'),
        manuals=word('使用指南', 'Guides'), faq_label=word('常见问题', 'FAQ'), preview=link('preview'),
        guides='\n'.join(link(k) for k in PAGES if k not in ('home', 'preview')),
        appearance=word('网站外观', 'Appearance'), modes=modes, get=word('下载', 'Download'),
        feedback=word('反馈问题', 'Report an issue'), history=word('版本记录', 'Releases'),
        license=word('开源许可', 'License'), routing=word('端口分流示例', 'Example proxy routes'),
        profile_a=word('浏览器 A', 'Profile A'), profile_b=word('浏览器 B', 'Profile B'),
        system=word('系统代理', 'System'), hk=word('香港', 'Hong Kong'), tokyo=word('东京', 'Tokyo'),
        sg=word('新加坡', 'Singapore'), demo_link=word('试试切换线路', 'Try switching routes')
    )
    if key == 'multiportproxy':
        # 两种语言共用相同的控件和可复制示例，避免协议选项或默认值随翻译改变。
        builder = (SOURCE / 'port-address.html').read_text(encoding='utf-8').strip()
        values['port_builder'] = indent_html(expand(builder, dict(
            local_port=word('本地端口', 'Local port'), protocol=word('代理协议', 'Protocol'),
            platform=word('运行命令的系统', 'Command platform'),
            copy_url=word('复制地址', 'Copy URL'), copy_command=word('复制命令', 'Copy command'),
            local_only=word('仅在浏览器内生成文本，不上传端口号，也不访问本机服务。',
                            'Generated in your browser. No port numbers are uploaded or connections tested.'),
        )), '    ').lstrip()
    if key == 'home':
        # 先填入独立章节的资源路径，再将章节注入首页。未知占位符直接报错，避免漏掉下载版本。
        for name in ('demo', 'download', 'faq'):
            values[name] = expand(source(name), values)
        values['switchboard'] = expand((SOURCE / 'switchboard.html').read_text(encoding='utf-8').strip(), values)
        values['directory'] = values['guides']
    values['main'] = indent_html(expand(content, values), '      ')
    html = expand((SOURCE / 'layout.html').read_text(encoding='utf-8'), values)
    assert '{{' not in html, path
    return html


def build(write):
    outputs = {}
    ns = 'http://www.sitemaps.org/schemas/sitemap/0.9'
    sitemap = ET.Element('urlset', xmlns=ns)
    for key, page in PAGES.items():
        for lang in LANG:
            path = route(key, lang)
            outputs[PUBLIC / path / 'index.html'] = render(key, lang)
            entry = ET.SubElement(sitemap, 'url')
            ET.SubElement(entry, 'loc').text = BASE + path
            # lastmod 只随正文与重要导航的真实修改更新，避免每次部署都刷新抓取信号。
            ET.SubElement(entry, 'lastmod').text = page['modified']
    ET.indent(sitemap)
    outputs[PUBLIC / 'sitemap.xml'] = ET.tostring(sitemap, encoding='unicode', xml_declaration=True) + '\n'
    outdated = []
    for file, content in outputs.items():
        if file.exists() and file.read_text(encoding='utf-8') == content:
            continue
        if write:
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(content, encoding='utf-8')
        else:
            outdated.append(str(file.relative_to(ROOT)))
    if outdated:
        raise SystemExit('请先运行 python3 scripts/build-site.py --write 更新 ' + ', '.join(outdated))
    print(f'{len(outputs)-1} HTML pages and sitemap match website/ (v{VERSION})')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--write', action='store_true', help='写入发布目录，默认仅检查变更')
    build(parser.parse_args().write)
