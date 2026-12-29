'use strict';
// 自动组的实际选择来自运行中的系统内核。独立测速不会修改这里的选路结果。
let liveGroups = {}, pollSerial = 0, currentRoute = {};
const hasSystem = () => Boolean(appState.systemProxy?.nodeId || appState.tun?.enabled || appState.systemEntry?.lanIp);
async function pollGroups() {
  if (document.hidden || !$('view-system').classList.contains('active') && !$('view-dashboard').classList.contains('active')) return;
  const serial = ++pollSerial;
  if (systemBusy) return;
  if (!hasSystem() || appState.catalog?.mode === 'direct') { liveGroups = {}; return; }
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
function locateCurrent(groupId) {
  // 组内定位落在本组的直接选择（也可能是另一个组），首页仍定位最终出口。
  // 只依赖稳定的 ID，先清除过滤条件，再渲染目标，避免重名节点串组。
  const groupMenu=groupId && appState.catalog?.groups.find(g=>g.id===groupId);
  const selected=groupMenu && resolveRoute(groupMenu,new Map(),liveGroups,id=>id).steps[0];
  if (!$('view-system').classList.contains('active')) navigate('system');
  const step = selected || currentRoute.location || currentRoute.steps?.at(-1);
  if (!step) return;
  const {group,choice,control} = step;
  $('groupSearch').value = '';
  // 定位优先于隐藏条件，否则无法找回当前选中但已超时的出口。
  $('hideTimeout').setAttribute('aria-pressed','false');
  // 聚焦最后一层，每个祖先都可能重复包含数百个节点。没有唯一出口时只定位组标题。
  if (!groupId) expanded.clear();
  if (choice || groupId) expanded.add(group);
  renderSystemProxy();
  const selector = control ? '' : choice ? `[data-group="${CSS.escape(group)}"][data-member="${CSS.escape(choice)}"]` : `[data-expand="${CSS.escape(group)}"]`;
  const target = control ? $(control) : $('groupList').querySelector(selector);
  if (!target) return notify('代理组已变化，请重试');
  located = control ? null : {selector,group,choice,leaf:currentRoute.leaf,source:appState.catalog.source};
  const tile = target.closest('.member-tile') || target;
  // 来源选择框已随标题移到主内容区之外，定位下一组时也要移除它的高亮。
  document.querySelector('#view-system .located,.system-actions .located')?.classList.remove('located');
  // 组内与页面是两层滚动容器。先完成组内跳转再平滑移动外层，避免自动组刷新中断长距离动画。
  const grid = tile.closest('.members');
  if (grid) grid.scrollTop += tile.getBoundingClientRect().top-grid.getBoundingClientRect().top-(grid.clientHeight-tile.clientHeight)/2;
  (grid || tile).scrollIntoView({block:'center',behavior:matchMedia('(prefers-reduced-motion: reduce)').matches?'instant':'smooth'});
  if (!target.disabled) target.focus({preventScroll:true});
  void tile.offsetWidth;
  tile.classList.add('located');
  if (!choice && !control) notify('当前组没有确定的单一出口，已定位到代理组');
}
$('dashLocate').onclick = () => locateCurrent();

const defaultUrl = 'https://www.gstatic.com/generate_204';
const urlField = $('delayUrl');
// 同一节点切换输入网址后清空上次结果。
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
const singleProbes = new Map();
function measurementScope() {
  const source = appState.catalog?.source;
  const revision = source==='manual' ? appState.nodes.filter(n=>!n.subscriptionId).map(n=>[n.id,n.server,n.remotePort]) : appState.subscriptions.find(s=>s.id===source)?.updatedAt;
  const dependencies=source?.startsWith('custom:') || Object.keys(appState.advanced?.links || {}).length
    ? [appState.subscriptions.map(s=>[s.id,s.updatedAt]),appState.nodes.map(n=>[n.id,n.server,n.remotePort])] : null;
  return JSON.stringify([source,revision,appState.advanced?.revision,dependencies,appState.catalog?.delayKeys,urlField.value.trim()]);
}
function resetMeasurements() {
  const key = measurementScope();
  if (key === measurementKey) return;
  // 旧轮次即便晚于新请求返回，也不能把不同 URL 或订阅的样本混在一起排序。
  delayRun?.abort();
  delayRun = null;
  for (const run of singleProbes.values()) run.abort();
  singleProbes.clear();
  measurementKey = key;
  measured.clear(); resultVersion++;
  $('testState').textContent = '';
}
urlField.oninput = () => { resetMeasurements(); renderSystemProxy(); };
$('resetDelay').onclick = () => {
  rememberDelayUrl();
  urlField.value = defaultUrl; urlField.oninput();
};
const timedOut = sample=>/超时|timed? ?out/i.test(sample?.error || '');
// 同一个节点可以在不同组使用不同的测试地址。键只含节点 ID 和后端生成的
// 地址标识；订阅中的 URL 参数不进入前端、浏览器存储和日志。
function targetFor(id, group) {
  const key = urlField.value.trim()===defaultUrl && appState.catalog?.delayKeys?.[group];
  return {id, group:key ? group : undefined, key:key ? JSON.stringify([id,key]) : id};
}
function routeTarget() {
  const group=[...(currentRoute.steps || [])].reverse().find(step=>appState.catalog?.delayKeys?.[step.group])?.group;
  return targetFor(currentRoute.node?.id,group);
}
function delayTone(result) {
  if (result?.error) return 'bad';
  if (!(result?.delay>0)) return 'idle';
  return result.delay<300?'good':result.delay<500?'slow':'bad';
}
function delayHint(result, fallback) {
  if (result?.error) return result.error;
  if (result?.retried) return result.fallback ? '重试成功，显示首次请求耗时' : '重试成功，首连 '+result.firstDelayMs+' ms';
  if (result?.fallback) return '未确认连接复用，显示首次请求耗时';
  return result?.firstDelayMs != null ? '首连 '+result.firstDelayMs+' ms' : fallback;
}
function delayText(key, fallback='测速') {
  const result = measured.get(key);
  if (!result) return fallback;
  if (result.error) return timedOut(result) ? '超时' : '失败';
  if (!result.delay && result.firstDelayMs != null) return '仅首连';
  return result.delay ? `${result.delay} ms${result.fallback?' *':''}` : '测速中…';
}

// 子组只测当前实际选择的出口，避免对其所有候选额外再发一整轮请求。
// 自动组没有有效出口时不伪造选择。负载均衡组可在自身标题下测试各个成员。
function probeTarget(item, owner, groups, nodes, runtime) {
  if (nodes.has(item)) return targetFor(item,owner);
  const child=groups.get(item);
  if (!child) return null;
  const path=resolveRoute(child,groups,runtime,id=>id);
  if (!nodes.has(path.leaf)) return null;
  const nested=[...path.steps].reverse().find(step=>appState.catalog?.delayKeys?.[step.group]);
  return targetFor(path.leaf,nested?.group || owner);
}
function collectMembers(groupId) {
  const {groups:menus,source}=appState.catalog;
  const groups=new Map(menus.map(g=>[g.id,g])),nodes=new Set(appState.nodes.map(n=>n.id));
  const runtime=hasSystem() && liveGroups.source===source ? liveGroups : {};
  const selected=groupId ? [groups.get(groupId)] : menus;
  const targets=[];
  for (const g of selected) {
    if (!g) continue;
    for (const id of g.members) {
      const target=probeTarget(id,g.id,groups,nodes,runtime);
      if (target) targets.push(target);
    }
  }
  return targets;
}

// 大订阅经常有多个引用同一批节点的组。先测当前能看到的成员，包括组内滚动到
// 列表末尾的情况。只改变本轮请求顺序，实际节点、组网址、排序和去重键均不改变。
function orderDelayTargets(input) {
  const pending=new Map(input.map(t=>[t.key,t]));
  if (pending.size<=32) return [...pending.values()];
  const visible=[];
  for (const grid of $('groupList').querySelectorAll('.members')) {
    const rect=grid.getBoundingClientRect();
    const top=Math.max(rect.top,0),bottom=Math.min(rect.bottom,innerHeight);
    if (top>=bottom) continue;
    for (const button of grid.querySelectorAll('[data-measure]')) {
      const key=button.dataset.measure;
      if (!pending.has(key)) continue;
      const box=button.getBoundingClientRect();
      if (box.top>=bottom) break;
      if (box.bottom<=top) continue;
      visible.push(pending.get(key));
      pending.delete(key);
    }
  }
  return visible.concat([...pending.values()]);
}

// fetch 的分块边界并不等于 JSON 行边界。增量解码跨块的中文错误信息，
// 流中断或用户取消即停止消费，避免慢请求把结果写回新的订阅。
async function readTestResults(path, payload, receive, signal) {
  const response=await fetch('/api'+path,{
    method:'POST', signal,
    headers:{'Content-Type':'application/json','Accept':'application/x-ndjson','X-PortShunt-UI':window.__PORTSHUNT_UI__ || '1'},
    body:JSON.stringify(payload)
  });
  if (!response.ok) throw Error((await response.json()).error || '测速任务中断');
  const reader=response.body.getReader(),decode=new TextDecoder();
  let buffer='';
  try {
    while (!signal?.aborted) {
      const {value,done}=await reader.read();
      buffer+=decode.decode(value,{stream:!done});
      const lines=buffer.split('\n');
      buffer=lines.pop();
      for(const line of lines) {
        if (!line) continue;
        receive(JSON.parse(line));
      }
      if (done) {
        // 容忍最后一行没有换行符的响应，仍检查索引和整批实际完成数。
        if (buffer.trim()) receive(JSON.parse(buffer));
        break;
      }
    }
  } finally {reader.releaseLock();}
}
async function measure(input, single=false) {
  if (!input.length) return;
  const url=urlField.value.trim();
  try {
    const parsed=new URL(url);
    if (!/^https?:$/.test(parsed.protocol) || parsed.username || parsed.password || url.includes('#') || /\s/.test(url)) throw Error();
  } catch { return notify('请填写有效的 HTTP 或 HTTPS 测速网址'); }
  resetMeasurements();
  if (!single && delayRun) return;
  const source=appState.catalog.source, targets=orderDelayTargets(input).filter(t=>!singleProbes.has(t.key));
  if (!targets.length) return;
  const total=targets.length, run=new AbortController(), key=targets[0].key;
  if (single) singleProbes.set(key,run);
  else delayRun=run;
  const active=()=>single ? singleProbes.get(key)===run : delayRun===run;
  const remaining=new Set(targets);
  let success=0,message='',timer;
  if (!single || !delayRun) $('testState').textContent='';
  // 每个实际结果都刷新等待上限，不会因为几百个节点排队就中断整轮。
  const watchdog=()=>{
    clearTimeout(timer);
    timer=setTimeout(()=>run.abort('timeout'),30000);
  };
  const receive=(target,data)=>{
    if (!active() || run.signal.aborted || !remaining.delete(target)) return;
    watchdog();
    const key=target.key;
    // 批次仍要收齐每个索引，但单点重测接手后，旧结果不能再覆盖它或清掉它的等待状态。
    if (measured.get(key)?.pending!==run) return;
    if (data.delay>0 || data.firstDelayMs>0) {
      measured.set(key,data);
      success++;
    } else {
      message=data.error || '未获得有效延迟';
      measured.set(key,{error:message});
    }
    // disabled 只控制能否重复点击。每个已完成的按钮同步更新文案、颜色与悬停说明，
    // 同一节点在其他展开组里的副本也一起变更，排序延后到整轮结束。
    for (const btn of $('groupList').querySelectorAll(`[data-measure="${CSS.escape(key)}"]`)) {
      btn.textContent=delayText(key);
      btn.dataset.tone=delayTone(measured.get(key));
      btn.title=delayHint(measured.get(key),'单独测试该节点');
    }
    // 流式结果只在当前可见成员变为超时时重绘，不在每个完成事件后重建全部卡片。
    if (isEnabled('hideTimeout') && timedOut(measured.get(key))) {
      resultVersion++;
      renderSystemProxy();
    }
    if (key===routeTarget().key) syncDashboardDelay();
  };
  for(const {key} of targets) measured.set(key,{pending:run});
  try {
    watchdog();
    resultVersion++; renderSystemProxy();
    if (total===1) {
      const [{id,group}]=targets;
      receive(targets[0],await api('/diagnostics/delay',{method:'POST',body:{source,id,url,group},signal:run.signal}));
    } else {
      const payload={source,url,targets:targets.map(({id,group})=>({id,group}))};
      await readTestResults('/diagnostics/delays',payload,sample=>receive(targets[sample.index],sample),run.signal);
    }
    if (!run.signal.aborted && remaining.size) throw Error('测速任务中断');
    if (active() && !run.signal.aborted && success && !url.includes('?')) rememberDelayUrl(url);
  } catch (error) {
    if (!active()) return;
    message=run.signal.reason==='timeout'?'测速超时':error.message;
    if (!run.signal.aborted || run.signal.reason==='timeout') {
      for(const {key} of targets) if(measured.get(key)?.pending===run) measured.set(key,{error:message});
      if (success) $('testState').textContent=message;
    }
  } finally {
    clearTimeout(timer);
    if (active()) {
      // 手动取消时静默收尾，已返回的节点结果仍保留。超时和网络错误
      // 继续走原来的报错分支，不能把用户未主动取消的失败一并隐藏。
      if (run.signal.aborted && run.signal.reason!=='timeout') $('testState').textContent='';
      else if(!success && message){
        if (!single || !delayRun) $('testState').textContent=message;
        notify(message);
      }
      if (single) singleProbes.delete(key);
      else delayRun=null;
      run.abort();
      for (const {key} of remaining) if(measured.get(key)?.pending===run) measured.delete(key);
      resultVersion++;
      syncDashboardDelay();
      renderSystemProxy();
    }
  }
}
$('groupTest').onclick = () => {
  if (delayRun) return delayRun.abort();
  const filtered = $('groupSearch').value.trim();
  const targets = filtered ? [...$('groupList').querySelectorAll('[data-probe]')].map(buttonTarget) : collectMembers();
  if (!targets.length) return notify('没有匹配的可测节点');
  measure(targets);
};
function buttonTarget(button) {
  return targetFor(button.dataset.probe,button.dataset.targetGroup);
}
$('dashDelay').onclick = () => { if (currentRoute.node) measure([routeTarget()],true); };
