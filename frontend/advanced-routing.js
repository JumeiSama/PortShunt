'use strict';
// 组合来源、代理组、链路均保存内部 ID，显示名只用于查找与阅读。这样相同地区名、
// 服务商改名和排序变化不会把原选择悄悄指向另一条线路。
(() => {
  const studio = $('routingStudio'), tools = $('routingTools'), content = $('routingContent');
  const status = $('routingStatus'), actions = $('routingActions');
  const h = escapeHtml, t = text => window.psT?.(text) || text;
  const tr = text => h(t(text)), key = prefix => prefix + crypto.randomUUID();
  const copy = value => JSON.parse(JSON.stringify(value));
  const post = (action, body = {}) => api('/advanced', {method: 'POST', body: {action, ...body}});
  const attrs = (flag, name) => flag ? ' ' + name : '';
  const checked = on => attrs(on, 'checked'), disabled = off => attrs(off, 'disabled');
  const option = (id, label, value) => `<option value="${h(id)}"${attrs(value === id, 'selected')}>${h(label)}</option>`;
  const button = (action, label, cls = 'button button-small', extra = '') =>
    `<button type="button" class="${cls}" data-do="${action}" ${extra}>${tr(label)}</button>`;
  const kinds = ['select', 'smart', 'url-test', 'fallback', 'load-balance'];
  const ruleKinds = {domain:'完整域名',suffix:'域名后缀',keyword:'关键词',cidr:'IP 网段',geoip:'GEOIP',
    geosite:'GEOSITE',asn:'自治系统编号',process:'进程名',port:'目标端口',network:'网络类型'};
  const ruleTargets = {proxy:'默认出口',direct:'直连',reject:'拒绝',drop:'丢弃'};
  const config = () => appState.advanced || {links:{}, ports:{}, profiles:[]};
  const node = id => appState.nodes.find(n => n.id === id);
  const source = n => n.subscriptionId || 'manual';
  let data, draft, selected, original, picker, preview, timer, seq = 0, mode, busy = false;
  let map, sources, search, chainResults, testId, auto;
  const nameOf = n => sources.get(source(n)) || t('已失效来源');
  const nodeLabel = n => `${n.name} · ${nameOf(n)} · ${n.server}:${n.remotePort}`;
  const group = () => mode === 'profile' && draft.groups.find(g => g.id === selected);
  const title = id => map.get(id)?.name || draft.groups?.find(g => g.id === id)?.name || t('失效成员');
  const memberList = () => mode === 'profile' ? group().members : draft.candidates;

  // 浏览器画出路径用于编辑。保存和测速仍调用 Rust 校验整张图，以免订阅刚好刷新时
  // 依据旧的界面快照发起错误连接。固定端口可覆盖首个前置，后续中转沿用共享链路。
  function path(id, links = config().links, via = null) {
    const ids = [];
    let error = '';
    while (id) {
      if (ids.includes(id)) { error = t('代理链不能循环引用'); break; }
      if (ids.length === 8) { error = t('代理链最多包含 8 个节点'); break; }
      ids.unshift(id);
      id = (ids.length === 1 && via) || links?.[id];
    }
    return {ids, error};
  }
  function showPath(current, direct) {
    const el = $('routingPath'), id = current.leaf;
    const broken = !direct && config().broken?.[id];
    const hops = id && !direct && config().links?.[id] ? path(id).ids : [];
    const label = hops.map(id => node(id)?.name || t('失效节点')).join(' → ');
    el.textContent = broken ? t('链路已阻断') : label;
    el.title = broken ? t(broken) : label;
    el.hidden = !el.textContent;
    el.classList.toggle('warning', !!broken);
    $('openChain').disabled = !appState.nodes.length;
    $('openComposite').disabled = systemBusy;
  }
  function row(n) {
    const saved = config().ports?.[n.id], fault = config().blocked?.[n.id];
    if (!saved && !config().links?.[n.id] && !fault) return '';
    const id = saved?.selected || n.id;
    const hops = path(id, config().links, id === n.id ? saved?.via : null).ids;
    const text = hops.map(id => node(id)?.name || t('失效节点')).join(' → ');
    const detail = fault ? t(fault) : (saved?.candidates.length ? t('智能选择') + ' · ' : '') + text;
    return `<button type="button" class="route-row${fault?' route-broken':''}" data-route-owner="${h(n.id)}" title="${h(detail)}">${h(detail)}</button>`;
  }
  window.psRouting = {path, showPath, row};

  function report(message = '', warning = false) {
    status.textContent = message;
    status.classList.toggle('route-broken', warning);
  }
  function working(on) {
    busy = on;
    for (const part of [tools, content, actions]) part.inert = on;
    $('routingClose').disabled = on;
    studio.setAttribute('aria-busy', String(on));
  }
  function ask(question, accept) {
    return new Promise(resolve => {
      const alert = $('routingConfirm');
      $('routingQuestion').textContent = t(question);
      $('routingDiscard').textContent = t(accept);
      $('routingKeep').onclick = () => alert.close('cancel');
      $('routingDiscard').onclick = () => alert.close('accept');
      alert.returnValue = '';
      alert.onclose = () => resolve(alert.returnValue === 'accept');
      alert.showModal();
      $('routingKeep').focus();
    });
  }
  // 原生 dialog 的 Esc 默认会直接关闭。自定义确认让用户能够安全切换配置，
  // 并避免使用 WebView 中支持不一致的 window.confirm。
  const dirty = () => JSON.stringify(draft) !== original;
  const abandon = async () => !dirty() || await ask('放弃尚未保存的修改？', '放弃修改');
  async function close() { if (!busy && await abandon()) studio.close(); }
  $('routingClose').onclick = close;
  studio.oncancel = event => {event.preventDefault(); close();};
  studio.onclose = () => {seq++; clearTimeout(timer); draft = null;};

  // 打开时一次性取本地草稿，五秒轮询不会重置用户输入。revision 防止另一窗口、
  // 订阅删除或备份恢复发生在编辑期间，保存时覆盖新数据。
  async function open(kind, owner, rules = false) {
    if (studio.open || busy) return;
    const serial = ++seq;
    mode = kind;
    $('routingTitle').textContent = t(kind === 'profile' ? '自定义配置' : '代理链');
    tools.replaceChildren(); content.replaceChildren(); actions.replaceChildren();
    report(t('正在读取线路配置…')); working(true); studio.showModal();
    try {
      data = await post('list');
      if (serial !== seq) return;
      map = new Map(appState.nodes.map(n => [n.id,n]));
      sources = new Map(appState.subscriptions.map(sub => [sub.id,sub.name]));
      sources.set('manual', t('手动导入'));
      if (kind === 'profile') {
        const current = data.profiles.find(p => p.id === appState.catalog?.source);
        startProfile(current || data.profiles[0], rules);
      } else {
        const fallback = map.get(currentRoute?.leaf) || map.values().next().value;
        const target = owner || fallback?.id;
        if (!map.has(target)) throw Error(t('请先导入节点'));
        startChain(target, !!owner);
      }
    } catch (err) {
      studio.close(); notify(err.message);
    } finally { working(false); }
  }
  $('openComposite').onclick = () => open('profile');
  $('editCompositeRules').onclick = () => open('profile', null, true);
  $('openChain').onclick = () => open('chain');
  $('portRoute').onclick = () => {if (portDraft?.id) open('chain',portDraft.id);};
  $('nodeRows').addEventListener('click', event => {
    const id = event.target.closest('[data-route-owner]')?.dataset.routeOwner;
    if (id) open('chain',id);
  });

  function clearPicker() { picker = {query:'', origin:'', limit:48}; }
  function newGroup() {
    const current = appState.catalog?.source;
    return {id:key('group:'), name:t('代理组') + ' ' + ((draft?.groups?.length || 0) + 1),
      kind:'select', members:[], sources:sources.has(current) ? [current] : [], include:'', exclude:''};
  }
  function startProfile(profile, rules = false) {
    draft = profile ? copy(profile) : {id:key('custom:'), name:'', groups:[], rules:[]};
    if (!draft.groups.length) draft.groups.push(newGroup());
    original = JSON.stringify(draft); preview = null;
    selected = rules ? 'rules' : draft.groups[0].id;
    clearPicker(); renderProfile();
    if (!profile) $('routeName').focus();
  }
  function renderProfile() {
    const persisted = data.profiles.some(p => p.id === draft.id);
    tools.innerHTML = `<div class="rs-profile-tools">
      <select aria-label="${tr('选择配置')}" id="routeProfile">${persisted ? '' : option('',t('新建配置'),'')}
        ${data.profiles.map(p => option(p.id,p.name,draft.id)).join('')}</select>
      ${button('new','新建') + button('delete','删除','button button-small danger', disabled(!persisted))}
      <label class="rs-name">${tr('配置名称')}<input id="routeName" autocomplete="off" maxlength="80" placeholder="${tr('例如，工作线路')}" value="${h(draft.name)}"></label></div>`;
    content.innerHTML = `<aside><div class="rs-groups"></div>${button('add-group','＋ 添加代理组','link-button')}
        <button type="button" class="rs-tab rules-tab" data-do="rules" aria-pressed="${selected==='rules'}">
        <b>${tr('独立规则')}</b><span>${draft.rules.length}</span></button></aside><div class="rs-body"></div>`;
    actions.innerHTML = button('cancel','取消','button') + button('save','保存','button') +
      button('activate','保存并选用','button button-primary');
    renderGroupTabs();
    if (selected === 'rules') drawRules();
    else drawGroup();
    schedulePreview();
  }
  function renderGroupTabs() {
    content.querySelector('.rs-groups').innerHTML = draft.groups.map((g,i) => {
      const count = preview?.groups?.find(item => item.id===g.id)?.count;
      return `<button type="button" class="rs-tab" data-do="group" data-index="${i}" aria-pressed="${selected===g.id}">
        <b>${h(g.name || t('未命名组'))}</b><small>${tr(kindNames[g.kind])}</small><span>${count ?? '–'}</span></button>`;
    }).join('');
  }
  function schedulePreview() {
    clearTimeout(timer);
    const serial = ++seq;
    preview = null;
    if (!draft.name.trim()) {report(t('先填写配置名称，再检查成员与规则。'));return;}
    report(t('正在检查成员与规则…'));
    timer = setTimeout(async () => {
      try {
        const result = await post('preview',{profile:draft});
        if (serial !== seq || !studio.open) return;
        preview = result;
        renderGroupTabs();
        const cur = result.groups.find(item => item.id === selected);
        if (cur && $('rsMatches')) {
          $('rsMatches').textContent = cur.count + ' ' + t('个成员') + ' · ' + cur.sample.map(title).join('、') + (cur.count>cur.sample.length?'…':'');
          $('rsMatches').title = $('rsMatches').textContent;
        }
        const note = result.broken ? ` · ${result.broken} ${t('条链路已阻断')}` : '';
        report(`${result.groups.length} ${t('个代理组')} · ${result.rules} ${t('条配置规则')}${note}`, !!result.broken);
      } catch (err) {
        if (serial !== seq) return;
        report(err.message,true);
        renderGroupTabs();
        if ($('rsMatches')) $('rsMatches').textContent = '';
      }
    },280);
  }
  function orderButtons(i, size, scope) {
    const make = (dir,icon,label,off) => button(scope+'-'+dir, icon, 'rs-square',
      `data-index="${i}" aria-label="${tr(label)}" title="${tr(label)}"${disabled(off)}`);
    return `<div class="rs-order">${make('up','↑','上移',!i)}${make('down','↓','下移',i===size-1)}${make('remove','×','移除',scope==='group' && size===1)}</div>`;
  }
  // 地区预设只根据订阅的节点名提供可编辑的正则，不把命名推断当作 IP 地理检测。
  // 保存的仍是普通包含表达式，订阅更新、导入旧备份和后端预览共用同一个 Rust 匹配器。
  // 短代码限制左右 ASCII 字母，允许 HK01、[US] 等常见命名，避免把 Austria 判为 US。
  const regions = [
    ['HK','香港','Hong Kong','HKG'],['TW','台湾|臺灣|台北|臺北','Taiwan','TPE|Taipei'],
    ['JP','日本|东京|東京|大阪','Japan','Tokyo|Osaka|NRT|KIX'],['SG','新加坡|狮城|獅城','Singapore','SIN'],
    ['US','美国|美國|洛杉矶|洛杉磯|纽约|紐約|西雅图','United States','USA|America|Los Angeles|Seattle|New York|LAX|SJC'],
    ['KR','韩国|韓國|首尔|首爾','South Korea','Korea|Seoul|ICN'],['MO','澳门|澳門','Macao','Macau'],
    ['GB','英国|英國|伦敦|倫敦','United Kingdom','UK|London|Britain|LHR'],
    ['DE','德国|德國|法兰克福','Germany','Frankfurt|FRA'],['FR','法国|法國|巴黎','France','Paris'],
    ['NL','荷兰|荷蘭|阿姆斯特丹','Netherlands','Amsterdam|AMS'],['CA','加拿大|多伦多|温哥华','Canada','Toronto|Vancouver'],
    ['AU','澳大利亚|澳洲|悉尼|雪梨','Australia','Sydney|Melbourne'],['IN','印度','India','Mumbai'],
    ['MY','马来西亚|馬來西亞|吉隆坡','Malaysia','Kuala Lumpur'],['TH','泰国|泰國|曼谷','Thailand','Bangkok'],
    ['ID','印度尼西亚|印尼','Indonesia','Jakarta'],['VN','越南','Vietnam','Hanoi'],
    ['PH','菲律宾|菲律賓','Philippines','Manila'],['TR','土耳其','Türkiye','Turkey|Istanbul'],
    ['BR','巴西','Brazil','Sao Paulo'],['RU','俄罗斯|俄羅斯','Russia','Moscow'],
    ['CH','瑞士','Switzerland','Zurich'],['IT','意大利|義大利','Italy','Milan'],['ES','西班牙','Spain','Madrid']
  ].map(([code,names,english,aliases])=>{
    const flag=String.fromCodePoint(...[...code].map(c=>c.charCodeAt(0)+127397));
    const words=[code,english,aliases].filter(Boolean).join('|').replaceAll(' ','[ _-]?');
    const local=code==='IN'?'印度(?:$|[^尼])':names;
    return {code,english,zh:names.split('|')[0],pattern:'(?i)(?:'+local+'|'+flag+'|(?:^|[^a-z])(?:'+words+')(?:[^a-z]|$))'};
  });
  const regionId = value => !value ? '' : regions.find(r=>r.pattern===value)?.code || 'custom';
  function regionOptions(value) {
    const current = regionId(value), en = document.documentElement.lang === 'en';
    return option('',t('不限地区'),current) +
      regions.map(r=>option(r.code,(en ? r.english : r.zh)+' · '+r.code,current)).join('') +
      '<option value="custom" disabled'+attrs(current==='custom','selected')+'>'+tr('自定义正则')+'</option>';
  }
  function drawGroup() {
    const g = group(), index = draft.groups.indexOf(g);
    const origins = new Set([...sources.keys(), ...g.sources]);
    const subgroups = draft.groups.filter(item => item.id !== g.id);
    const nested = subgroups.length ? `<section class="rs-block">
      <h3>${tr('嵌套代理组')}</h3>
      <div class="rs-chips">${subgroups.map(item =>
        `<label><input type="checkbox" data-member-id="${h(item.id)}"${checked(g.members.includes(item.id))}${disabled(g.kind === 'smart' && !g.members.includes(item.id))}>${h(item.name || t('未命名组'))}</label>`
      ).join('')}</div></section>` : '';
    content.querySelector('.rs-body').innerHTML = `<div class="rs-group-head">
      <label>${tr('组名')}<input id="rsGroupName" value="${h(g.name)}" maxlength="80"></label>
      <label>${tr('选路方式')}<select id="rsGroupKind">${kinds.map(k => option(k,t(kindNames[k]),g.kind)).join('')}</select></label>
      ${orderButtons(index,draft.groups.length,'group')}</div>
      ${g.kind === 'smart' ? `<p class="rs-note">${tr('仅选具体节点。约每分钟分批探测，结合 24 小时成功率、延迟与抖动，正常切换后保持 5 分钟。')}</p>` : ''}
      <section class="rs-block"><h3>${tr('动态来源')}</h3>
      <p>${tr('勾选的来源会随订阅更新。名称筛选仅影响动态成员，手选项始终保留。')}</p>
      <div class="rs-chips">${[...origins].map(id =>
        `<label class="${sources.has(id)?'':'route-broken'}"><input type="checkbox" data-source-id="${h(id)}"${checked(g.sources.includes(id))}>${h(sources.get(id)||t('已失效来源'))}</label>`
      ).join('')}</div>
      <div class="rs-halves rs-filters">
      <label>${tr('地区预设')}<select id="rsRegion" title="${tr('按节点名匹配地区，实际出口请在端口健康中核对。')}">${regionOptions(g.include)}</select></label>
      <label>${tr('包含正则')}<input id="rsInclude" maxlength="512" autocomplete="off" value="${h(g.include)}" placeholder="(?i)HK|香港"></label>
      <label>${tr('排除正则')}<input id="rsExclude" maxlength="512" autocomplete="off" value="${h(g.exclude)}" placeholder="(?i)试用|test"></label></div>
      <div id="rsMatches"></div></section>${nested}
      <section class="rs-block"><h3>${tr('手选成员')}</h3>${pickerHtml()}</section>`;
    fillPicker();
  }
  function drawRules() {
    const rows = draft.rules.map((r,i) => {
      const target = r.action.group?.id || r.action;
      return `<div class="rs-rule" data-rule="${i}">
        <span>${i+1}</span>
        <select data-field="kind" aria-label="${tr('匹配类型')}">${Object.entries(ruleKinds).map(([k,v])=> option(k,t(v),r.kind)).join('')}</select>
        <input data-field="value" aria-label="${tr('匹配内容')}" maxlength="254" value="${h(r.value)}" placeholder="${h(ruleExample(r.kind))}">
        <select data-field="action" aria-label="${tr('规则出口')}">
          ${Object.entries(ruleTargets).map(([k,v])=>option(k,t(v),target)).join('')}
          <optgroup label="${tr('代理组')}">${draft.groups.map(g=>option(g.id,g.name,target)).join('')}</optgroup></select>
        ${orderButtons(i,draft.rules.length,'rule')}</div>`;
    }).join('');
    content.querySelector('.rs-body').innerHTML = `<section class="rs-rule-head"><h3>${tr('独立规则')}</h3>
      <p>${tr('仅在本配置的规则模式中生效。先匹配全局规则，再自上而下匹配此列表，未命中时使用默认出口。')}</p>
      ${rows || `<div class="rs-empty">${tr('暂无独立规则')}</div>`}
      ${button('add-rule','＋ 添加规则','button button-small',disabled(draft.rules.length>=128))}</section>`;
  }
  function pickerHtml() {
    return `<div id="rsChosen" class="rs-chosen"></div><div class="rs-search">
      <select id="rsOrigin" aria-label="${tr('筛选节点来源')}">${option('',t('全部来源'),picker.origin)}
      ${[...sources].map(([id,name]) => option(id,name,picker.origin)).join('')}</select>
      <input type="search" id="rsSearch" value="${h(picker.query)}" aria-label="${tr('筛选节点')}" placeholder="${tr('搜索名称、地址或来源')}">
      </div><div id="rsOptions"></div>`;
  }
  // 大订阅先显示前 48 个命中项，搜索在全量上进行。已选区不分页，即使订阅
  // 已经删除也能看到并移除缺失成员。位置按钮还决定手动组和故障转移组的初始顺序。
  function fillPicker() {
    if (!$('rsOptions')) return;
    const list = memberList(), ids = new Set(list);
    $('rsChosen').innerHTML = list.map((id,i) => {
      const n = map.get(id), missing = !n && !draft.groups?.some(item=>item.id===id);
      return `<div class="${missing?'route-broken':''}">
          <b title="${h(n?nodeLabel(n):title(id))}">${h(n?n.name+' · '+nameOf(n):title(id))}</b>
          ${orderButtons(i,list.length,'member')}</div>`;
    }).join('');
    const query = picker.query.trim().toLowerCase();
    const filtered = [...map.values()].filter(n=>n.id!==draft.owner && (!picker.origin || picker.origin===source(n))
      && (!query || nodeLabel(n).toLowerCase().includes(query)));
    const rows = filtered.slice(0,picker.limit).map(n => `<label title="${h(nodeLabel(n))}">
        <input type="checkbox" data-member-id="${h(n.id)}"${checked(ids.has(n.id))}>
        <span><b>${h(n.name)}</b><small>${h(nameOf(n))} · ${h(n.protocol.toUpperCase())} · ${h(n.server)}:${h(n.remotePort)}</small></span></label>`);
    if (filtered.length>picker.limit) rows.push(button('more','显示更多','link-button'));
    $('rsOptions').innerHTML = rows.join('') || `<p>${tr('没有匹配节点')}</p>`;
  }

  function startChain(owner, fixed) {
    const saved = data.ports?.[owner];
    draft = {owner,fixed,via:(fixed?saved?.via:data.links?.[owner]) || null,
      candidates:fixed ? [...(saved?.candidates||[])] : [], reset:false};
    // 编辑期间智能策略仍可能换线。提交时按打开时的端口与实际出口复核，避免旧草稿覆盖新身份。
    if (fixed) {
      draft.expectedPort = map.get(owner)?.localPort;
      draft.expectedExit = saved?.selected || owner;
    }
    auto = draft.candidates.length>0;
    testId = fixed && draft.candidates.includes(saved?.selected) ? saved.selected : owner;
    original = JSON.stringify(draft);
    search = {owner:'',via:''};
    chainResults = {};
    clearPicker(); renderChain();
  }
  function nodeOptions(field) {
    const owner = field==='owner', value = draft[field], needle=search[field].trim().toLowerCase();
    const choices = [...map.values()].filter(n =>
      (owner ? !draft.fixed || n.enabled && n.localPort : n.id!==draft.owner)
      && (!needle || nodeLabel(n).toLowerCase().includes(needle) || String(n.localPort).includes(needle))
    );
    let html = owner ? '' : option('',t(draft.fixed?'沿用共享链路':'无前置节点'),value||'');
    if (value && !choices.some(n=>n.id===value)) {
      html += option(value,map.has(value)?nodeLabel(map.get(value)):t('失效节点'),value);
    }
    const opts = choices.map(n => {
      const marker = owner && draft.fixed ? ':' + n.localPort + ' · ' : '';
      return option(n.id,marker+nodeLabel(n),value);
    }).join('');
    return html + opts;
  }
  function chainSelector(field,label) {
    return `<div class="rs-select-pair">
      <label for="rs-${field}">${tr(label)}</label>
      <input type="search" data-filter="${field}" aria-label="${tr(field==='owner'?'筛选出口':'筛选前置')}" value="${h(search[field])}" placeholder="${tr('筛选节点')}">
      <select id="rs-${field}">${nodeOptions(field)}</select></div>`;
  }
  function renderChain() {
    tools.innerHTML = `<div class="rs-path-tools"><div class="segments">
      ${button('shared','共享链路','',`aria-pressed="${!draft.fixed}"`)}
      ${button('fixed','固定端口','',`aria-pressed="${draft.fixed}"${disabled(!appState.nodes.some(n=>n.enabled&&n.localPort))}`)}
      </div><p>${tr(draft.fixed?'仅覆盖本端口主节点的前置。候选出口使用各自的共享链路。':'系统代理、TUN 和未设置独立前置的固定端口共用。')}</p></div>`;
    const candidates = draft.fixed ? `<section class="rs-block rs-auto">
      <label class="rs-enable"><input type="checkbox" id="rsAuto"${checked(auto)}>${tr('允许此端口自动切换出口')}</label>
      <p>${tr('默认固定原身份。启用后可能改变公网 IP，仅在主节点和已选候选间切换。')}</p>
      ${auto ? `<p class="rs-note">${tr('约每分钟分批探测。综合成功率、抖动和延迟，连续失败时优先切至本轮已验证的候选。')}</p>
        <h3>${tr('候选出口')}</h3>${pickerHtml()}` : ''}
      </section>` : '';
    content.innerHTML = `<div class="rs-body rs-chain">
      ${chainSelector('owner',draft.fixed?'绑定主节点':'出口节点')}
      ${chainSelector('via','前置节点')}
      <div id="rsPath"></div>
      <div class="rs-path-bottom"><p>${tr('单独测试会经过该跳之前的全部节点。每项均为从本机经该跳至测试站点的累计延迟。')}</p>
        ${button('test','测试整条链')}</div>
      ${candidates}
      <section class="rs-block rs-links"><h3>${tr('已配置的链路')}</h3><div id="rsLinks"></div></section>
    </div>`;
    actions.innerHTML = button('cancel','取消','button') + button('save','保存链路','button button-primary');
    drawPath(); fillPicker(); showLinks();
  }
  function showLinks() {
    const records = [...map.values()].filter(n => draft.fixed ? data.ports[n.id] : data.links[n.id]);
    $('rsLinks').innerHTML = records.map(n=>{
      const saved = draft.fixed ? data.ports[n.id] : null;
      const chain = path(saved?.selected || n.id, data.links, saved?.selected?null:saved?.via);
      const desc = chain.ids.map(title).join(' → ');
      return `<button type="button" data-do="switch-owner" data-id="${h(n.id)}" title="${h(nodeLabel(n))}">
        <b>${h(draft.fixed?':'+n.localPort:nameOf(n))}</b><span>${h(desc)}</span></button>`;
    }).join('') || `<p>${tr('暂无单独设置')}</p>`;
  }
  function draftPath() {
    // 共享前置为 null 表示明确清除，端口前置为 null 表示继承，两种语义必须区分。
    const links = {...data.links};
    if (!draft.fixed) links[draft.owner] = draft.via;
    const result = path(testId,links,draft.fixed && testId===draft.owner ? draft.via : null);
    if (result.ids.some(id=>!map.has(id))) result.error = t('前置节点已失效');
    return result;
  }
  function drawPath() {
    if (!draft.candidates.includes(testId)) testId=draft.owner;
    const result = draftPath(), saved = data.ports[draft.owner];
    const live = saved?.selected || draft.owner;
    const showAuto = draft.fixed && auto;
    const choices = [draft.owner,...draft.candidates].map(id=>
      option(id,(id===draft.owner?t('主节点'):t('候选出口')) + ' · ' + title(id),testId)
    ).join('');
    const liveName = map.get(live);
    const line = showAuto ? `<div class="rs-live">
      <span>${tr('当前出口')} · <b>${h(liveName?nodeLabel(liveName):t('失效节点'))}</b></span>
      ${saved?.selected ? button('reset','恢复主节点','link-button',disabled(draft.reset)) : ''}
      <select aria-label="${tr('预览与测试出口')}" id="rsTestId">${choices}</select></div>` : '';
    const steps = result.ids.map((id,index) => {
      const end = index === result.ids.length-1, n = map.get(id);
      const sample = chainResults[testId]?.[id];
      const first = sample?.first;
      const failed = sample && !sample.ms && !first;
      const label = !sample ? '单独测试' : failed ? '测试失败' : sample.ms ? sample.ms+' ms' : '仅首连';
      const hint = first ? ' title="'+h(t('首连 '+first+' ms'))+'"' : '';
      const canEdit = n && !end && id!==draft.owner;
      return `<li>
        <div class="rs-hop-label">${tr(end?'出口':'中转')} ${index+1}</div>
        <b title="${h(n?nodeLabel(n):'')}">${h(n?.name || t('失效节点'))}</b>
        <small>${h(n?nameOf(n):'')}</small>
        <div class="rs-hop-actions">${button('probe',label,'link-button'+(failed?' route-broken':''),`data-id="${h(id)}"${hint}${disabled(!!result.error)}`)}
        ${canEdit?button('edit-hop','编辑','link-button',`data-id="${h(id)}"`):''}</div></li>`;
    }).join('');
    $('rsPath').innerHTML = line + `<ol class="rs-steps"><li class="rs-device"><svg aria-hidden="true" viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="13" rx="2"/><path d="M7 21h10M12 17v4"/></svg>${tr('本机')}</li>${steps}</ol>`;
    const issue = result.error || (showAuto && !draft.candidates.length ? t('请至少添加一个候选出口') : '');
    actions.querySelector('[data-do="save"]').disabled = !!issue;
    content.querySelector('[data-do="test"]').disabled = !!result.error;
    const reset = draft.reset || draft.fixed && saved?.selected && !draft.candidates.includes(saved.selected);
    report(issue || (reset ? t('保存后将恢复主节点') : t('前置失效时阻断连接，不回退到直连。')), !!issue);
  }

  async function test(through) {
    if (draftPath().error) return;
    working(true);
    report(t('正在通过代理链测试…'));
    try {
      const candidate = testId === draft.owner ? null : testId;
      const result = await post('test',{revision:data.revision,route:draft,through,candidate});
      const readings = Object.entries(result.delays).map(([id,ms])=>[id,{ms,first:result.firstDelays?.[id]}]);
      chainResults[testId] = {...chainResults[testId],...Object.fromEntries(readings)};
      drawPath();
      const failed = readings.some(([,v])=>!v.ms && !v.first);
      report(t(failed?'部分节点测试失败，请检查上游。':'链路测试完成'),failed);
    } catch(err) { report(err.message,true); }
    finally { working(false); }
  }

  async function commit(action) {
    if (busy) return;
    const remove = action==='delete';
    if (remove && !await ask('删除这份自定义配置及其独立规则？','删除配置')) return;
    clearTimeout(timer); seq++; working(true);
    report(t(mode==='profile'&&!remove?'正在用内核校验配置…':'正在更新线路…'));
    try {
      const revision = data.revision;
      if (remove) await post('remove',{revision,id:draft.id});
      else if (mode==='profile') await post('save',{revision,profile:draft,activate:action==='activate'});
      else await post('route',{revision,route:draft});
      // 只在事务成功后撤销旧的选路和 IP 显示。打开的端口备注表单保留未提交的输入。
      liveGroups={}; pollSerial++; renderedGroups=''; studio.close();
      await refresh(); pollGroups();
      if (onPage('routing')) loadRules();
      notify(t(remove?'配置已删除':action==='activate'?'配置已选用':'线路设置已保存'));
    } catch(err) { report(err.message,true); }
    finally {working(false);}
  }
  function updateOrdered(list, operation, index) {
    if (operation==='remove') list.splice(index,1);
    else {
      const to = index+(operation==='up'?-1:1);
      if (to>=0 && to<list.length) [list[index],list[to]] = [list[to],list[index]];
    }
  }
  function toggle(list,id,on) {
    if (on && !list.includes(id)) list.push(id);
    if (!on && list.includes(id)) list.splice(list.indexOf(id),1);
  }
  function membersChanged() {
    const box=$('rsOptions'), offset=box?.scrollTop || 0;
    fillPicker();
    if(box)box.scrollTop=offset;
    if (mode==='profile') {
      for (const check of content.querySelectorAll('.rs-chips [data-member-id]')) check.checked=memberList().includes(check.dataset.memberId);
      schedulePreview();
    } else {drawPath();}
  }
  function showGroup(id) {selected=id; clearPicker(); renderProfile();}
  function switchChain(id,fixed) {
    if (!map.has(id)) return;
    startChain(id,fixed);
  }
  studio.addEventListener('click',async event=>{
    const bn = event.target.closest('[data-do]');
    if (!bn || busy) return;
    const action=bn.dataset.do, index=Number(bn.dataset.index);
    if (action==='cancel') return close();
    if (action==='activate'||action==='save'||action==='delete') return commit(action);
    if (action==='new') {if (await abandon()) startProfile(null); return;}
    if (action==='group') return showGroup(draft.groups[index].id);
    if (action==='rules') return showGroup('rules');
    if (action==='add-group') {
      if (draft.groups.length>=64) return report(t('最多可添加 64 个代理组'),true);
      const next = newGroup();
      draft.groups.push(next); showGroup(next.id); $('rsGroupName').select(); return;
    }
    if (action==='add-rule') {
      draft.rules.push({kind:'suffix',value:'',action:'proxy'});
      renderProfile(); content.querySelector('.rs-rule:last-of-type [data-field=value]')?.focus(); return;
    }
    if (action==='more') {picker.limit+=48; return fillPicker();}
    if (action==='probe'||action==='test') return test(bn.dataset.id || null);
    if (action==='reset') {draft.reset=true; testId=draft.owner; drawPath();return;}
    if (['shared','fixed','edit-hop','switch-owner'].includes(action)) {
      const fixed=action==='fixed'||action==='switch-owner'&&draft.fixed;
      let owner=bn.dataset.id || draft.owner;
      if (fixed && !map.get(owner)?.enabled) owner=appState.nodes.find(n=>n.enabled&&n.localPort)?.id;
      if ((owner!==draft.owner || fixed!==draft.fixed) && await abandon()) switchChain(owner,fixed);
      return;
    }
    const [scope,op]=action.split('-');
    if (scope==='member') {
      updateOrdered(memberList(),op,index); membersChanged();
    } else if (scope==='group') {
      if (op==='remove') {
        const id=draft.groups[index].id;
        if (draft.rules.some(r=>r.action.group?.id===id) || draft.groups.some(g=>g.members.includes(id))) {
          return report(t('此组仍被规则或其他组引用，请先移除引用。'),true);
        }
        if (!await ask('从配置中移除此代理组？','移除')) return;
      }
      updateOrdered(draft.groups,op,index);
      showGroup(group()?.id || draft.groups[0].id);
    } else if (scope==='rule') {
      const scroll=content.querySelector('.rs-body').scrollTop;
      updateOrdered(draft.rules,op,index); renderProfile();
      content.querySelector('.rs-body').scrollTop=scroll;
    }
  });

  studio.addEventListener('input',event=>{
    const el=event.target, value=el.value;
    if (busy) return;
    if (el.dataset.filter) {
      const field=el.dataset.filter;
      search[field]=value;
      $('rs-'+field).innerHTML=nodeOptions(field);
      return;
    }
    if (el.id==='rsSearch') {
      picker.query=value; picker.limit=48; fillPicker(); $('rsOptions').scrollTop=0; return;
    }
    if (mode!=='profile') return;
    if (el.id==='routeName') draft.name=value;
    else if (el.id==='rsGroupName') {group().name=value; renderGroupTabs();}
    else if (el.id==='rsInclude') {
      group().include=value;
      // 自定义内容一经变更立即同步预设状态，保留当前光标和排除条件。
      $('rsRegion').value=regionId(value);
    }
    else if (el.id==='rsExclude') group().exclude=value;
    else if (el.dataset.field==='value') draft.rules[Number(el.closest('[data-rule]').dataset.rule)].value=value;
    else return;
    schedulePreview();
  });
  studio.addEventListener('change',async event=>{
    const el=event.target,value=el.value;
    if (busy) return;
    if (el.id==='routeProfile') {
      if (await abandon()) startProfile(data.profiles.find(p=>p.id===value));
      else el.value=draft.id;
    } else if(el.id==='rsGroupKind') {group().kind=value; drawGroup(); renderGroupTabs(); schedulePreview();}
    else if(el.id==='rsRegion') {
      const g=group();
      if (regionId(g.include)==='custom' && !await ask('要替换当前包含正则吗？排除条件和手选节点将保留。','替换正则')) {
        el.value='custom'; return;
      }
      g.include=regions.find(r=>r.code===value)?.pattern || '';
      $('rsInclude').value=g.include;
      schedulePreview();
    }
    else if(el.dataset.sourceId) {toggle(group().sources,el.dataset.sourceId,el.checked);schedulePreview();}
    else if(el.id==='rsOrigin') {picker.origin=value;picker.limit=48;fillPicker();$('rsOptions').scrollTop=0;}
    else if(el.dataset.memberId) {
      if (mode==='chain' && el.checked && memberList().length>=32) {
        el.checked=false; report(t('每个固定端口最多可选 32 个候选出口'),true); return;
      }
      const id=el.dataset.memberId;
      toggle(memberList(),id,el.checked);
      const keyboard=el.matches(':focus-visible');
      membersChanged();
      if (keyboard) content.querySelector(`[data-member-id="${CSS.escape(id)}"]`)?.focus({preventScroll:true});
    } else if(el.id==='rs-owner') {
      if (await abandon()) switchChain(value,draft.fixed);
      else el.value=draft.owner;
    } else if(el.id==='rs-via') {
      draft.via=value||null; testId=draft.owner; chainResults={}; drawPath();
    } else if(el.id==='rsAuto') {
      if (!el.checked && draft.candidates.length && !await ask('清空候选并恢复固定出口？','恢复固定出口')) {
        el.checked=true; return;
      }
      auto=el.checked;
      if(!auto) {draft.candidates=[]; testId=draft.owner;}
      renderChain();
    } else if(el.id==='rsTestId') {testId=value;drawPath();}
    else if(el.dataset.field==='kind'||el.dataset.field==='action') {
      const rule = draft.rules[Number(el.closest('[data-rule]').dataset.rule)];
      if (el.dataset.field==='kind') {
        rule.kind=value;
        el.closest('[data-rule]').querySelector('input').placeholder=ruleExample(value);
      } else rule.action=value.startsWith('group:') ? {group:{source:draft.id,id:value}} : value;
      schedulePreview();
    }
  });
})();
