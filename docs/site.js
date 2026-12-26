'use strict';
(() => {
  const root = document.documentElement;
  const en = root.lang === 'en';
  const id = name => document.getElementById(name);
  const query = '(prefers-color-scheme: dark)';
  const system = matchMedia(query);
  // 静态站点的同源样式在本脚本执行前已加载。保留原生 @media，禁用脚本仍随系统；
  // 偏好覆盖时原位修改条件，不二次下载 CSS，也不在下一帧补刷页面底色。
  const palette = Array.from(id('site-style').sheet.cssRules).find(rule =>
    rule.media?.mediaText.includes('prefers-color-scheme'));
  const storageKey = 'portshunt-site-appearance';
  let preference = 'system';
  let viewer, openLink;

  // 在解析正文前读偏好。站点键名与客户端隔离，隐私模式禁用存储也可以切换。
  try { preference = localStorage.getItem(storageKey) || 'system'; } catch {}
  function applyScheme() {
    const dark = preference === 'system' ? system.matches : preference === 'dark';
    // 固定到当前明暗值，防止系统先重绘页面而 change 回调尚未换掉上一张图片。
    palette.media.mediaText = dark ? 'all' : 'not all';
    root.dataset.scheme = dark ? 'dark' : 'light';
    document.querySelectorAll('[data-mode]').forEach(button => {
      button.setAttribute('aria-pressed', String(preference === button.dataset.mode));
    });
    document.querySelectorAll('a[href*=".png"]').forEach(syncLink);
    // 打开原图时系统也可能改变配色。换掉图片节点，旧位图便不会残留在弹层里。
    if (viewer?.open) showOriginal(openLink);
  }
  applyScheme();
  system.addEventListener('change', () => { if (preference === 'system') applyScheme(); });
  window.addEventListener('storage', e => {
    if (e.key !== storageKey && e.key !== null) return;
    preference = e.newValue || 'system';
    applyScheme();
  });

  // 图片、大图链接、正文中的截图链接共享命名约定。保留 HTML 里的 picture 作为
  // 无脚本回退；脚本接管后只允许与当前主题匹配的加载事件显示图片，避免慢请求覆盖新选择。
  function syncLink(link) {
    const dark = root.dataset.scheme === 'dark';
    const lightURL = link.href.replace(/-dark\.png/, '.png');
    const darkURL = lightURL.replace('.png', '-dark.png');
    link.href = dark ? darkURL : lightURL;
    const img = link.querySelector('picture img');
    if (!img) return;
    const source = link.querySelector('source');
    // 等待延迟加载或切换主题时，图片会暂时隐藏。为链接保留当前图片的名称，
    // 让键盘焦点在图片可见之前也能说明将要打开的内容。
    link.setAttribute('aria-label', (en ? 'View full image · ' : '查看原图 · ') + img.alt);
    img.classList.remove('ready');
    link.setAttribute('aria-busy', 'true');
    img.onload = () => {
      if (!img.naturalWidth || img.currentSrc !== link.href) return;
      img.classList.add('ready');
      link.removeAttribute('aria-busy');
    };
    img.onerror = () => {
      // 资源不可用时展示图片替代文字，保留重试入口，绝不回退到另一套外观。
      if (img.currentSrc !== link.href) return;
      img.classList.add('ready');
      link.removeAttribute('aria-busy');
    };
    source.media = dark ? 'all' : 'not all';
    if (source.srcset !== darkURL) source.srcset = darkURL;
    if (img.src !== lightURL) img.src = lightURL;
    if (img.complete) img.onload();
  }

  function navigation() {
    const menu = id('menu');
    const closeMenu = () => menu.setAttribute('aria-expanded', 'false');
    const closePopups = except => {
      document.querySelectorAll('.popup[open]').forEach(p => { if (!p.contains(except)) p.open = false; });
    };
    menu.onclick = () => menu.setAttribute('aria-expanded', String(menu.getAttribute('aria-expanded') !== 'true'));
    document.addEventListener('click', event => {
      const target = event.target;
      closePopups(target);
      if (!menu.contains(target) && (!id('links').contains(target) || target.closest('a'))) closeMenu();
      if (target.closest('.manuals a')) closePopups(null);
    });
    document.addEventListener('focusin', e => {
      closePopups(e.target);
      if (!id('links').contains(e.target) && !menu.contains(e.target)) closeMenu();
    });
    document.addEventListener('keydown', e => {
      if (e.key !== 'Escape' || viewer?.open) return;
      const popup = document.querySelector('.popup[open]');
      if (popup) {
        popup.open = false;
        popup.querySelector('summary').focus();
      } else if (menu.getAttribute('aria-expanded') === 'true') {
        closeMenu();
        menu.focus();
      }
    });
    document.querySelectorAll('[data-mode]').forEach(button => {
      button.onclick = () => {
        preference = button.dataset.mode;
        try { localStorage.setItem(storageKey, preference); } catch {}
        applyScheme();
        button.closest('details').open = false;
        document.querySelector('.appearance summary').focus();
      };
    });
    // 每篇指南的目录直接复用正文锚点，不截获 URL、后退或浏览器页内搜索。
    const links = Array.from(document.querySelectorAll('.contents a'));
    if (!links.length) return;
    const headings = links.map(a => id(a.hash.slice(1)));
    function followHeading() {
      const last = document.documentElement.scrollHeight - innerHeight - scrollY < 2;
      const current = last ? headings[headings.length - 1] :
        headings.filter(h => h.getBoundingClientRect().top <= 128).pop() || headings[0];
      links.forEach((a, i) => {
        if (headings[i] === current) a.setAttribute('aria-current', 'location');
        else a.removeAttribute('aria-current');
      });
    }
    followHeading();
    window.addEventListener('scroll', followHeading, {passive:true});
  }

  function gallery() {
    const tabs = id('tabs');
    if (!tabs) return;
    const more = tabs.querySelector('details');
    const screen = id('screen');
    const full = id('full');
    const label = more.querySelector('summary span');
    const initialLabel = label.textContent;
    const dashboardAlt = screen.alt;
    // 中英文预览分别使用对应语言的桌面截图。用初始选中项判断首页，
    // 以便切回仪表盘时恢复完整的无障碍说明。
    const dashboard = tabs.querySelector('[aria-pressed=true]').dataset.image;
    const compact = matchMedia('(max-width: 760px)');
    function describe() {
      const active = tabs.querySelector('[aria-pressed=true]');
      const name = active.querySelector('b').textContent;
      const other = more.contains(active);
      // 小屏把长标题移到图片说明，给三个高频入口保留点击空间。横竖屏切换不重载图片。
      label.textContent = other && !compact.matches ? name : initialLabel;
      id('featureCopy').textContent = (compact.matches && other ? name + ' · ' : '') + active.querySelector('span').textContent;
    }
    compact.addEventListener('change', describe);
    tabs.addEventListener('click', e => {
      const button = e.target.closest('button[data-image]');
      if (!button) return;
      tabs.querySelectorAll('button').forEach(b => b.setAttribute('aria-pressed', String(b === button)));
      const name = button.querySelector('b').textContent;
      const other = more.contains(button);
      more.classList.toggle('selected', other);
      describe();
      more.open = false;
      if (other) more.querySelector('summary').focus({preventScroll:true});
      const file = button.dataset.image;
      screen.alt = file === dashboard ? dashboardAlt : 'PortShunt ' + name + (en ? ' view' : '界面');
      full.href = full.href.replace(/[^/]+\.png/, file + '.png');
      syncLink(full);
      id('zoom').href = full.href;
    });
  }

  function showOriginal(link) {
    openLink = link;
    const img = new Image();
    img.alt = link.querySelector('img')?.alt || link.textContent.trim();
    img.src = link.href;
    viewer.querySelector('.viewport').replaceChildren(img);
  }
  function lightbox() {
    // 使用原生 dialog 处理焦点限制、Escape 和关闭后焦点恢复。修饰键与无脚本浏览
    // 仍使用普通图片链接，用户可以保留新标签页、复制图片地址等操作。
    viewer = document.createElement('dialog');
    if (!viewer.showModal) return;
    const title = en ? 'App preview' : '界面预览';
    const actual = en ? 'Actual size' : '原始尺寸';
    const fit = en ? 'Fit to window' : '适应窗口';
    viewer.setAttribute('aria-label', title);
    viewer.innerHTML = '<div class="viewer-bar"><span></span><button></button><button autofocus></button></div><div class="viewport" tabindex="0"></div>';
    viewer.querySelector('span').textContent = title;
    const [zoom, close] = viewer.querySelectorAll('button');
    const viewport = viewer.querySelector('.viewport');
    close.textContent = en ? 'Close' : '关闭';
    close.onclick = () => viewer.close();
    viewer.addEventListener('click', e => { if (e.target === viewer) viewer.close(); });
    zoom.onclick = () => {
      zoom.textContent = viewport.classList.toggle('actual') ? fit : actual;
      viewport.scrollTo(0,0);
    };
    document.body.append(viewer);
    document.addEventListener('click', e => {
      const link = e.target.closest('a[href*=".png"]');
      if (!link || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
      e.preventDefault();
      showOriginal(link.id === 'zoom' ? id('full') : link);
      viewport.classList.remove('actual');
      zoom.textContent = actual;
      viewer.showModal();
      viewport.scrollTo(0,0);
    });
  }

  function demo() {
    if (!id('demo')) return;
    const steps = [...document.querySelectorAll('.stepper button')];
    const routes = [...id('routes').querySelectorAll('button')];
    const title = id('sceneTitle'), copy = id('sceneCopy'), hint = id('hint');
    const initialHint = hint.textContent;
    const initial = [title.textContent, copy.textContent];
    const exits = en ? ['Singapore 03', 'London 04', 'Direct'] : ['新加坡 03', '伦敦 04', '本机直连'];
    let exit = 0, stage = 0;
    // 演示只更新系统这一行，固定入口不参与重绘。启停 TUN 沿用手选的出口，
    // 切换出口也不改变 TUN 开关，两种操作的结果可以分别观察。
    function update(next, choice) {
      const name = exits[choice];
      const stories = en ? [initial,
        ['Switch the system exit', 'The system now uses ' + name + '. Profiles A and B keep their original routes.'],
        ['Route other apps with TUN', 'A virtual network interface can route traffic from apps without proxy settings. The two port assignments stay in place.']
      ] : [initial,
        ['系统换线，端口照旧', '系统当前使用' + name + '。浏览器 A 仍走香港，浏览器 B 仍走东京。'],
        ['没有代理选项，也能分流', '开启 TUN 后，使用虚拟网卡的应用也能按规则选择出口。两个端口仍绑定原节点。']
      ];
      const tun = next === 2;
      steps.forEach((b,i) => b.setAttribute('aria-pressed', String(i === next)));
      routes.forEach((b,i) => b.setAttribute('aria-pressed', String(i === choice)));
      id('demoTun').setAttribute('aria-checked', String(tun));
      [title.textContent, copy.textContent] = stories[next];
      id('source').textContent = tun ? (en ? 'Other apps' : '其他应用') : (en ? 'System' : '系统应用');
      id('via').textContent = tun ? 'TUN' : (en ? 'Group' : '代理组');
      id('exit').textContent = name;
      hint.textContent = next === 0 ? initialHint : (en ? 'Simulated exit: ' + name + '. Both profile routes stay fixed.' : '模拟出口为' + name + '，两个固定端口保持原线路。');
      if (choice !== exit && !matchMedia('(prefers-reduced-motion:reduce)').matches) {
        id('exit').animate([{opacity:.45,transform:'translateY(3px)'},{opacity:1,transform:'translateY(0)'}],
          {duration:200,easing:'cubic-bezier(.22,1,.36,1)'});
      }
      exit = choice;
      stage = next;
    }
    steps.forEach((button,i) => button.onclick = () => update(i, i === 0 ? 0 : i === 1 && stage === 0 ? 1 : exit));
    routes.forEach((button,i) => button.onclick = () => update(stage || 1, i));
    id('demoTun').onclick = () => update(stage === 2 ? 1 : 2, exit);
  }

  // 这个工具仅生成文本。固定主机、目标和命令选项，只允许十进制端口号进入可复制的命令。
  // 用文本框配数字键盘，避免原生数字控件悄悄接受指数、负号或截断超长输入。
  function portBuilder() {
    const builder = id('portBuilder');
    if (!builder) return;
    const port = id('localPort'), scheme = id('proxyScheme'), platform = id('curlPlatform');
    const message = id('portMessage'), initial = message.textContent;
    const buttons = builder.querySelectorAll('[data-copy]');
    let revision = 0;
    function render() {
      ++revision;
      const number = port.value.trim();
      const valid = /^[1-9][0-9]{0,4}$/.test(number) && Number(number) <= 65535;
      port.setAttribute('aria-invalid', String(!valid));
      buttons.forEach(button => { button.disabled = !valid; });
      // 无效时移除上一次结果，防止用户把旧端口误认为当前配置。
      if (!valid) {
        id('proxyURL').textContent = id('curlCommand').textContent = '—';
        message.textContent = en ? 'Enter a port from 1 to 65535 without leading zeros.' : '请输入 1 到 65535 之间的端口号，开头不能为 0。';
        return;
      }
      const host = '127.0.0.1:' + number;
      const socks = scheme.value === 'socks5';
      const program = platform.value === 'windows' ? 'curl.exe' : 'curl';
      // 带 h 的写法专用于 curl，让代理解析域名。应用设置保留常见的 socks5 地址格式。
      id('proxyURL').textContent = (socks ? 'socks5://' : 'http://') + host;
      id('curlCommand').textContent = program + ' --disable --noproxy localhost --max-time 15 --head --proxy ' +
        (socks ? 'socks5h://' : 'http://') + host + ' https://example.com/';
      message.textContent = initial;
    }
    builder.addEventListener('input', render);
    for (const button of buttons) {
      button.onclick = async () => {
        const atClick = ++revision;
        const value = id(button.dataset.copy);
        try {
          await navigator.clipboard.writeText(value.textContent);
          if (atClick !== revision) return;
          message.textContent = value.id === 'proxyURL'
            ? (en ? 'Proxy URL copied.' : '已复制代理地址。')
            : (en ? 'Test command copied.' : '已复制测试命令。');
        } catch {
          // 受限浏览器可能没有剪贴板写权限。选中原文，保留键盘和触屏的手动复制路径。
          if (atClick !== revision) return;
          window.getSelection()?.selectAllChildren(value);
          message.textContent = en ? 'Select the text and copy it manually.' : '请选中上方文本，手动复制。';
        }
      };
    }
    render();
    builder.hidden = false;
  }

  document.addEventListener('DOMContentLoaded', () => {
    applyScheme();
    navigation();
    // 旧版教程的深链接现在指向折叠问答。首次加载和同页切换都展开目标，保证正文可见。
    function revealAnswer() {
      const target = id(location.hash.slice(1));
      if (target?.matches('details') && !target.open) {
        target.open = true;
        target.scrollIntoView({block:'start'});
      }
    }
    revealAnswer();
    window.addEventListener('hashchange', revealAnswer);
    gallery();
    lightbox();
    demo();
    portBuilder();
    // 端口地址只取自页面里的固定示例。不会读取访客剪贴板、探测本机服务或修改系统设置。
    const result = id('copyResult');
    if (!result) return;
    let reset, request = 0;
    for (const button of document.querySelectorAll('[data-port]')) {
      const address = '127.0.0.1:' + button.dataset.port;
      const route = button.closest('.port-line').querySelector('.client').textContent;
      const label = (en ? 'Copy example address ' : '复制示例地址 ') + address;
      button.title = label;
      // 用可见的“地名 端口”开头，语音控制可按屏幕文字选择按钮，随后补充复制操作和来源。
      const visible = button.querySelector('span').textContent + ' ' + button.dataset.port;
      const action = en ? 'Copy example address for ' + route : '复制' + route + '的示例地址';
      button.setAttribute('aria-label', visible + ' · ' + action);
      button.disabled = false;
      button.onclick = async () => {
        // 连点多个端口时只播报最后一次操作，避免延迟的权限提示把新结果覆盖。
        const current = ++request;
        clearTimeout(reset);
        let message;
        try {
          await navigator.clipboard.writeText(address);
          message = (en ? 'Copied ' : '已复制 ') + address;
        } catch {
          // 剪贴板可能因权限或非 HTTPS 环境不可用，仍显示可手动选择的完整地址。
          message = (en ? 'Copy manually · ' : '请手动复制 ') + address;
        }
        if (request !== current) return;
        result.textContent = message;
        reset = setTimeout(() => { result.textContent = ''; }, 4500);
      };
    }
  });
})();
