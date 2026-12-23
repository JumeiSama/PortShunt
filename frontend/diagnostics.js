'use strict';
// 自动组的实际选择来自运行中的系统内核。独立测速不会修改这里的选路结果。
let liveGroups = {}, pollSerial = 0, currentRoute = {};
const hasSystem = () => Boolean(appState.systemProxy?.nodeId || appState.tun?.enabled || appState.systemEntry?.lanIp);
async function pollGroups() {
  if (document.hidden || !$('view-system').classList.contains('active') && !$('view-dashboard').classList.contains('active')) return;
  const serial = ++pollSerial;
  if (!hasSystem() || systemBusy || appState.catalog?.mode === 'direct') { liveGroups = {}; return; }
  try {
    const data = await monitor('system','groups');
    if (serial !== pollSerial || !hasSystem()) return;
    liveGroups = data.source === appState.catalog.source ? data : {};
  } catch { if (serial !== pollSerial) return; liveGroups = {}; }
  renderSystemProxy();
}
setInterval(pollGroups,4500);

// 默认出口可以嵌套多层。保留每层的组和选择，定位时只打开最后一层，避免按重名节点搜索。
function resolveRoute(start, groups, runtime, describe) {
  const steps = [], names = [], seen = new Set();
  let group = start, leaf;
  while (group && !seen.has(group.id)) {
    seen.add(group.id);
    const choice = group.kind === 'select' || group.kind === 'smart' ? group.selected : runtime.groups?.[group.id];
    if (group.kind === 'load-balance' || !group.members.includes(choice)) {
      steps.push({group:group.id});
      names.push(group.kind === 'load-balance' ? '负载均衡' : hasSystem() ? '等待内核返回' : kindNames[group.kind]);
      break;
    }
    steps.push({group:group.id,choice});
    names.push(describe(choice));
    group = groups.get(choice);
    if (!group) leaf = choice;
  }
  if (leaf && appState.advanced?.links?.[leaf]) {
    const path = window.psRouting?.path(leaf);
    if(path)names.splice(-1,1,...path.ids.map(describe));
  }
  return {steps, leaf, names, text:names.join('  →  ') || '尚未选择线路'};
}
let located;
function locateCurrent() {
  if (!$('view-system').classList.contains('active')) navigate('system');
  const step = currentRoute.location || currentRoute.steps?.at(-1);
  if (!step) return;
  const {group,choice,control} = step;
  $('groupSearch').value = '';
  // 聚焦最后一层，每个祖先都可能重复包含数百个节点。没有唯一出口时只定位组标题。
  expanded.clear();
  if (choice) expanded.add(group);
  renderSystemProxy();
  const selector = control ? '' : choice ? `[data-group="${CSS.escape(group)}"][data-member="${CSS.escape(choice)}"]` : `[data-expand="${CSS.escape(group)}"]`;
  const target = control ? $(control) : $('groupList').querySelector(selector);
  if (!target) return notify('代理组已变化，请重试');
  located = control ? null : {selector,leaf:currentRoute.leaf,source:appState.catalog.source};
  const tile = target.closest('.member-tile') || target;
  $('view-system').querySelector('.located')?.classList.remove('located');
  // 组内与页面是两层滚动容器。先完成组内跳转再平滑移动外层，避免自动组刷新中断长距离动画。
  const grid = tile.closest('.members');
  if (grid) grid.scrollTop += tile.getBoundingClientRect().top-grid.getBoundingClientRect().top-(grid.clientHeight-tile.clientHeight)/2;
  (grid || tile).scrollIntoView({block:'center',behavior:matchMedia('(prefers-reduced-motion: reduce)').matches?'instant':'smooth'});
  void tile.offsetWidth;
  tile.classList.add('located');
  if (!choice && !control) notify('当前组没有确定的单一出口，已定位到代理组');
}
$('locateCurrent').onclick = $('dashLocate').onclick = locateCurrent;

const defaultUrl = 'https://www.gstatic.com/generate_204';
const urlField = $('delayUrl');
// 旧版可选首次请求。统一用经确认的复用时间，首连仅保留在提示中。
// 测速网址只是可选偏好。WebView 拒绝存储或容量耗尽时，本次会话仍可正常测速。
const delayUrlKey = 'portshunt-delay-url';
try { urlField.value = localStorage.getItem(delayUrlKey) || defaultUrl; }
catch { urlField.value = defaultUrl; }
function rememberDelayUrl(url) {
  try {
    if (url) localStorage.setItem(delayUrlKey,url);
    else localStorage.removeItem(delayUrlKey);
  } catch { /* 保留输入框中的本次选择，不让存储异常打断测速或恢复默认。 */ }
}
let delayRun, measurementKey = '', measured = new Map(), resultVersion = 0;
function measurementScope() {
  const source = appState.catalog?.source;
  const revision = source==='manual' ? appState.nodes.filter(n=>!n.subscriptionId).map(n=>[n.id,n.server,n.remotePort]) : appState.subscriptions.find(s=>s.id===source)?.updatedAt;
  const dependencies=source?.startsWith('custom:') || Object.keys(appState.advanced?.links || {}).length
    ? [appState.subscriptions.map(s=>[s.id,s.updatedAt]),appState.nodes.map(n=>[n.id,n.server,n.remotePort])] : null;
  return JSON.stringify([source,revision,appState.advanced?.revision,dependencies,urlField.value.trim()]);
}
function resetMeasurements() {
  const key = measurementScope();
  if (key === measurementKey) return;
  // 旧轮次即便晚于新请求返回，也不能把不同 URL 或订阅的样本混在一起排序。
  delayRun?.abort();
  delayRun = null;
  measurementKey = key;
  measured.clear(); resultVersion++;
  $('testState').textContent = '';
}
urlField.oninput = () => { resetMeasurements(); renderSystemProxy(); };
$('resetDelay').onclick = () => {
  rememberDelayUrl();
  urlField.value = defaultUrl; urlField.oninput();
};
$('sortDelay').onchange = renderSystemProxy;
function delayHint(result, fallback) {
  if (result?.error) return result.error;
  return result?.firstDelayMs != null ? '首连 '+result.firstDelayMs+' ms' : fallback;
}
function delayText(id, fallback='测速') {
  const result = measured.get(id);
  if (!result) return fallback;
  if (result.error) return result.error.includes('超时') ? '超时' : '失败';
  if (!result.delay && result.firstDelayMs != null) return '仅首连';
  return result.delay ? `${result.delay} ms` : '测速中…';
}
// 组测速递归收集子组，跳过内置策略。相同节点即使属于多个分组也只请求一次。
function collectMembers(groupId) {
  const groups = new Map(appState.catalog.groups.map(g=>[g.id,g]));
  const seen = new Set(), ids = new Set(), nodes = new Set(appState.nodes.map(n=>n.id));
  function collect(id) {
    if (seen.has(id)) return;
    seen.add(id);
    if (nodes.has(id)) ids.add(id);
    else groups.get(id)?.members.forEach(collect);
  }
  collect(groupId);
  return [...ids];
}
async function measure(ids) {
  if (delayRun || !ids.length) return;
  const url = urlField.value.trim();
  try {
    const parsed = new URL(url);
    if (!/^https?:$/.test(parsed.protocol) || parsed.username || parsed.password || url.includes('#') || /\s/.test(url)) throw Error();
  } catch { return notify('请填写有效的 HTTP 或 HTTPS 测速网址'); }
  resetMeasurements();
  const source = appState.catalog.source, queue = [...new Set(ids)], total = queue.length;
  const run = delayRun = new AbortController();
  let count = 0, success = 0, message = '';
  const progress = () => $('testState').textContent = `已测试 ${count} / ${total} · 连通 ${success}`;
  const work = async () => {
    while (queue.length && delayRun === run && !run.signal.aborted) {
      const id = queue.shift();
      measured.set(id, {pending:true});
      // 内核探测本身限时 8 秒，另留启动和本地通信时间。逐个请求计时，
      // 一个失联的请求不会锁死首页，也不会把同组其他节点都当作超时。
      const request = new AbortController();
      const cancel = () => request.abort();
      run.signal.addEventListener('abort',cancel,{once:true});
      const timer = setTimeout(cancel, 15000);
      try {
        const data = await api('/diagnostics/delay',{method:'POST',body:{source,id,url},signal:request.signal});
        if (run.signal.aborted || run !== delayRun) return;
        if (!(data.delay > 0) && !(data.firstDelayMs >= 1)) throw Error('未获得有效延迟');
        measured.set(id,{delay:data.delay,firstDelayMs:data.firstDelayMs}); success++;
      } catch (e) {
        if (run.signal.aborted || run !== delayRun) return;
        message = request.signal.aborted ? '测速超时' : e.message;
        measured.set(id,{error:message});
        if (message.startsWith('请填写') || message.includes('订阅已变更')) queue.length = 0;
      } finally {
        clearTimeout(timer);
        run.signal.removeEventListener('abort',cancel);
      }
      count++; progress();
      // 测试过程中只改标签，不整体替换数百个卡片，延迟排序在本轮结束后统一应用。
      for (const btn of $('groupList').querySelectorAll(`[data-probe="${CSS.escape(id)}"]`)) btn.textContent = delayText(id);
    }
  };
  try {
    progress();
    const jobs = Array.from({length:Math.min(6,total)},work);
    resultVersion++; renderSystemProxy();
    await Promise.all(jobs);
    if (delayRun !== run) return;
    if (run.signal.aborted) $('testState').textContent = `已取消 · 完成 ${count} / ${total}`;
    else if (!success && message) { $('testState').textContent = message; notify(message); }
    else if (success && !url.includes('?')) rememberDelayUrl(url);
  } finally {
    // 先释放本轮，再刷新按钮。轮询中途切换订阅可能已启动新一轮，
    // 旧请求的收尾不能清空新样本或把仍在测速的按钮提前解锁。
    if (delayRun === run) {
      delayRun = null;
      run.abort();
      for (const [id,sample] of measured) if(sample.pending) measured.delete(id);
      resultVersion++;
      syncDashboardDelay();
      renderSystemProxy();
    }
  }
}
$('groupTest').onclick = () => {
  if (delayRun) return delayRun.abort();
  const filtered = $('groupSearch').value.trim();
  const ids = filtered ? [...$('groupList').querySelectorAll('[data-probe]')].map(b=>b.dataset.probe) : collectMembers('default');
  if (!ids.length) return notify('没有匹配的可测节点');
  measure(ids);
};
$('dashDelay').onclick = () => { if (currentRoute.node) measure([currentRoute.node.id]); };
