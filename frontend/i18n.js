'use strict';

// 文案全部来自随安装包分发的词典。订阅、地址、账户名和输入都留在本机，
// 切换语言不重建页面，不重置表单、连接选择、图表、滚动位置或 React 组件。
(() => {
  const words = window.__PORTSHUNT_WORDS__ || {};
  delete window.__PORTSHUNT_WORDS__;
  const chinese = /[\u3400-\u9fff]/;
  const slot = /\{(\d+)\}/g;
  const maxLength = 1536;
  let language = 'zh-CN', selected = language, templates;
  const attrs = ['title','aria-label','aria-description','aria-valuetext','placeholder','alt','label'];

  // 只有英文界面才需要准备模板。按首字符分桶，静态文案先做 O(1) 精确查找；
  // 以占位符开头的模板再按最长固定片段筛选，避免几百个正则扫描每一个节点。
  function compile() {
    const buckets = new Map();
    for (const [key,value] of Object.entries(words)) {
      const fields = Array.from(key.matchAll(slot), m => Number(m[1]));
      if (!fields.length) continue;
      const parts = key.split(/\{\d+\}/), first = parts[0][0] || '';
      const anchor = parts.reduce((a,b) => a.length >= b.length ? a : b);
      if (!buckets.has(first)) buckets.set(first,[]);
      buckets.get(first).push({parts, fields, anchor, value, size:parts.join('').length});
    }
    // “显示 3 / 10 个节点”比“10 个节点”具体，优先尝试整个句子以保护占位符。
    for (const rows of buckets.values()) rows.sort((a,b) => b.size-a.size);
    return buckets;
  }

  // 只接受从头到尾匹配的文案。用字面分隔符定位参数，不对错误消息、订阅名或
  // 其他外部输入构造正则，也不会把 $&、引号、HTML 或参数内的中文当作第二层模板。
  function match(text, rows) {
    if (!rows) return;
    for (const {parts,fields,anchor,value} of rows) {
      const end = parts[fields.length];
      if (!text.startsWith(parts[0]) || !text.endsWith(end) || !text.includes(anchor)) continue;
      const args = [];
      let start = parts[0].length, valid = true;
      for (let i = 0; i < fields.length; i++) {
        const divider = parts[i+1];
        const index = i === fields.length-1 ? text.length-end.length : text.indexOf(divider,start);
        if (index < start) { valid = false; break; }
        const arg = text.slice(start,index);
        if (!arg || (/^ (?:个|条|秒|行|时|分|项|次|活跃|后)/.test(divider) && !/^\d+$/.test(arg))) {
          valid = false;
          break;
        }
        args[fields[i]] = arg;
        start = index + divider.length;
      }
      if (valid) return value.replace(slot,(_,n) => args[Number(n)]);
    }
  }
  function translate(text) {
    if (typeof text !== 'string' || text.length > maxLength || !chinese.test(text)) return text;
    if (Object.prototype.hasOwnProperty.call(words,text)) return words[text];
    templates ||= compile();
    return match(text,templates.get(text[0])) || match(text,templates.get('')) || text;
  }
  window.psT = text => language === 'en' ? translate(text) : text;

  // 隐藏原生控件与玻璃控件会互相读取标题。原始文字只按 DOM 节点弱引用保存，
  // 删除列表项即可释放，不维护包含域名、组名或错误详情的全局翻译历史。
  const originals = new WeakMap();
  function remember(node,key,raw,out) {
    let data = originals.get(node);
    if (!data) originals.set(node, data = Object.create(null));
    data[key] = {raw,out};
  }

  // 此处只标记由业务组件展示的原始数据。禁止在配置源、日志、脚本等区域递归，
  // 同时允许翻译 textarea 的提示/读屏名称。节点名恰好是“系统代理”也应原样显示。
  const skip = 'script,style,code,pre:not(#logOutput),textarea,[contenteditable],[translate=no],.codeInner .source > pre,.codeInner .source > div,.gutter';
  const dataLabels = [
    '.node-name', '.server-cell', '#systemSource option:not([value=""]):not([value=manual])', '.mini-port b', '.subscription-details > b',
    '.node-group-toggle:not([data-fold=manual]) strong',
    '.group-summary:not([data-expand=default]) b', '.group-summary small',
    '.member:not([data-member=DIRECT]):not([data-member=REJECT]):not([data-member=REJECT-DROP]) b',
    '#portTitle', '#assetRows .asset > div:nth-child(2) > b',
    '#importedRules .asset div', '#tunInterfaces option', '#exitScope option:not([value=system]):not([value=local]):not([value=offline])',
    '#iconScope option:not([value=""])', '#nodeSource option:not([value=""]):not([value=manual])', '#assetSource option:not([value=""])',
    '#routeChoice option:not([value=DIRECT]):not([value=REJECT]):not([value=REJECT-DROP])',
    '#rulesForm optgroup option', '#routingContent optgroup option',
    '.rs-chips label', '#rsOptions label', '#rsOptions b', '#rsOptions small', '#rsChosen b',
    '#rsPath b', '#rsPath li small', '#rsOrigin option:not([value=""])', '#routeProfile option:not([value=""])',
    '.rs-tab[data-do=group] b', '.editorBrand span', '.pickList label', '.memberTokens button span',
    '.pathLabels span[title]:not([title=""])', '.pathLabels strong', '.connector + .dest',
    '.quality-copy small', '.live-row small[title]', '.detail-app strong', '.failure-row b',
    '.health-row > div:first-child b', '.health-row > div:first-child small:not(.issue):not(.healthy)',
    'option:not([value])'
  ].join(',');

  // 仅分解由应用拼接的状态摘要。对用户提供的字符串不做任意子串替换；
  // 包含动态节点名的按钮直接使用整句模板，以免把名字当作按钮逐段翻译。
  const status = '#portHealthSummary,#exitNote,#exitResult,.quality-copy b,.service-line,.service-line span,#assetRows small,.mainCell small,#liveStatus,#archiveNotice,.range-result,#portCommands small,#systemCommands small';
  // 同一中文在表头、导航和正文中含义不同。只缩短屏幕上的控件文字，
  // title 和 aria-label 保留完整操作名，窄窗口也能看清列的边界。
  function compact(el,text) {
    if (el.tagName === 'OPTION' && el.value === '0' && text === '关闭') return 'Off';
    if (text === '订阅' && el.matches('.nav-item')) return 'Subscriptions';
    if (text === '端口代理' && el.matches('.nav-item')) return 'Port proxy';
    if (text === '多端口代理' && el.matches('.nav-item,.rail span')) return 'Multi-port';
    if (text === '已选' && el.tagName === 'TH') return 'On';
    if (text === '本次流量 / 连接' && el.tagName === 'TH') return 'Traffic / active';
    if (text === '规则' && el.closest('#profileEditor')) return 'Rules';
    if (text === '订阅' && el.closest('.band')) return 'Subscription';
    if (text === '订阅链接' && el.closest('.infoPage')) return 'URL';
    if (text === '订阅名称' && el.closest('.infoPage')) return 'Name';
    if (text === '下载路线' && el.closest('.infoPage')) return 'Route';
    if (text === '自动测速' && el.closest('.group-summary,#profileEditor')) return 'URL test';
    if (text === '代理入口 · 1 个内核运行中') return 'Proxy entries · 1 engine running';
  }
  function contextual(el,text) {
    if (el.matches('.subscription-details small[title]')) {
      // 主机名是订阅元数据，只对后面的更新时间和代理组数应用整句翻译。
      const split = text.indexOf(' · 更新于 ');
      if (split > 0) return text.slice(0,split+3) + translate(text.slice(split+3));
    }
    if (el.classList.contains('service-line')) {
      // 服务地区是一条补充证据；保留句末标点，分别匹配服务状态、证据和地区。
      const line = text.replace(/ 页面地区参考：([A-Z]{2})。$/,(_,code) => ' ' + translate('页面地区参考：'+code+'。'));
      // WebKitGTK 较早版本不支持正则后行断言，先把完整句子的边界替换为换行。
      return line.replace(/。 /g,'。\n').split(/(\s+·\s+|\n|：)/).map(part => {
        if (part === '\n') return ' ';
        if (part === '：') return ' · ';
        if (part.endsWith('。') && translate(part) === part) return translate(part.slice(0,-1)) + '.';
        return translate(part);
      }).join('');
    }
    if (el.matches(status) || el.matches('#profileEditor option'))
      return text.split(/(\s+·\s+|\n)/).map(part => translate(part)).join('');
    return text;
  }
  // 使用当前值比对上一次的实际译文，避免把轮询刚写入的新值覆盖成过时的状态。
  function localize(node,el,key,raw) {
    if (!raw || raw.length > maxLength) return;
    const prior = originals.get(node)?.[key];
    if (prior?.out === raw) {
      if (language === 'zh-CN') return prior.raw;
      return;
    }
    if (language !== 'en' || !chinese.test(raw)) return;
    const text = raw.trim();
    if (!text || ((key === '' || key === 'title') && el.matches(dataLabels))) return;
    if (el.id === 'logOutput' && !['等待日志…','未找到匹配日志','暂无运行日志'].includes(text)) return;
    const value = (!key && compact(el,text)) || translate(text);
    const localized = value === text ? contextual(el,text) : value;
    if (!localized || localized === text) return;
    const output = raw.replace(text,() => localized);
    remember(node,key,raw,output);
    return output;
  }
  function attr(el,key) {
    const value = localize(el,el,key,el.getAttribute(key));
    if (value !== undefined) el.setAttribute(key,value);
  }
  function walk(node) {
    if (node.nodeType === 3) {
      const value = localize(node,node.parentElement,'',node.data);
      if (value !== undefined) node.data = value;
      return;
    }
    if (node.nodeType !== 1 || node.namespaceURI !== 'http://www.w3.org/1999/xhtml') return;
    if (node.tagName === 'TEXTAREA' || !node.matches(skip)) {
      for (const key of attrs) if (node.hasAttribute(key)) attr(node,key);
      if (node.tagName !== 'TEXTAREA') for (let child=node.firstChild;child;child=child.nextSibling) walk(child);
    }
  }

  // 同一轮的 DOM 变化只处理最外层新增节点和具体变动的属性。折线图、画布、样式、
  // 选中状态和输入值均不在观察范围。中文界面完全停用观察器，避免空闲扫描整个页面。
  const observer = new MutationObserver(records => {
    const nodes = new Set(), attributes = [];
    for (const record of records) {
      if (record.type === 'attributes') attributes.push(record);
      else if (record.type === 'characterData') nodes.add(record.target);
      else for (const added of record.addedNodes) nodes.add(added);
    }
    for (const node of nodes) {
      // 每秒更新最多的是计数和速率，它们绝大多数没有可翻译文字。
      if (node.nodeType === 3 && (node.length > maxLength || !chinese.test(node.data))) continue;
      if (!node.isConnected || node.parentElement?.closest(skip)) continue;
      let parent = node.parentElement;
      while (parent && !nodes.has(parent)) parent = parent.parentElement;
      if (!parent) walk(node);
    }
    for (const {target,attributeName} of attributes) {
      if (!target.isConnected || nodes.has(target) || target.parentElement?.closest(skip)) continue;
      if (target.tagName === 'TEXTAREA' || !target.matches(skip)) attr(target,attributeName);
    }
    // 此回调只改文字节点和展示属性，取出自身刚生成的记录以免再排一轮微任务。
    observer.takeRecords();
  });

  function systemLanguage() {
    const code = window.__PORTSHUNT_LOCALE__ || navigator.language || 'en';
    return /^zh(?:[-_]|$)/i.test(code) ? 'zh-CN' : 'en';
  }
  window.psSetLanguage = value => {
    selected = value;
    const next = value === 'system' ? systemLanguage() : value === 'en' ? 'en' : 'zh-CN';
    if (next === language) return language;
    observer.disconnect();
    language = next;
    document.documentElement.lang = language;
    walk(document.documentElement);
    if (language === 'en') observer.observe(document.documentElement,{
      subtree:true,childList:true,characterData:true,attributeFilter:attrs
    });
    // 部分控件显示的是其他控件的副本，直接复用原始状态源。同步标题不触发导航或 API。
    const view = document.getElementById('viewName'), nav = document.querySelector('.nav-item.active');
    if (view && nav) view.textContent = nav.title;
    for (const [id,source] of [['usageSource','trafficScope'],['serviceScope','exitScope']]) {
      const label = document.getElementById(id), option = document.getElementById(source)?.selectedOptions[0];
      if (label && option && label.textContent) {
        label.textContent = option.text;
        if (id === 'serviceScope') label.title = option.text;
      }
    }
    document.dispatchEvent(new Event('portshunt:language'));
    return language;
  };
  window.addEventListener('languagechange',() => {
    if (selected === 'system') window.psSetLanguage('system');
  });
  // 原生确认框没有 DOM 节点。保留阻塞式确认的原有返回值和取消逻辑。
  const confirm = window.confirm.bind(window);
  window.confirm = message => confirm(window.psT(message));
})();
