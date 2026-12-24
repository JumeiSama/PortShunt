"use strict";
// 规则与普通偏好分别保存。轮询只刷新未在编辑的部分，避免覆盖尚未提交的输入。
let rulesDirty = false;
let ruleDraft = [], editingPorts=false, savingRules=false, ruleBase=[];
const ruleBuffers=new Map();
// 额外状态只存在界面，按对象跟随移位。重新载入与保存后创建新对象，
// 不向配置文件写入勾选标记，也不会因删除、切换范围或下次保存误同步。
const syncToPorts=new WeakSet();
// 行号是实际匹配优先级。新增、已保存仅为两种显示分区，不能把从实时连接
// 插入首位的草稿误排到末尾，也不能因两个同内容的旧规则而移动错误的行。
const savedRows=new WeakSet();
function populateRules() {
  ruleBase=savedRules();
  ruleDraft=ruleBase.map(rule=>({...rule}));
  for (const rule of ruleDraft) savedRows.add(rule);
}
function portSelection() {
  return ruleDraft.flatMap((rule,index)=>syncToPorts.has(rule)?[index]:[]);
}
function syncButton(rule) {
  if (editingPorts) return '';
  const blocked=rule.kind==='process', on=syncToPorts.has(rule);
  const hint=blocked?'端口代理无法识别来源进程':rule.action.group?
    '同步到端口代理，使用各端口绑定的节点':'本次保存时同步到端口代理';
  return `<button type="button" data-sync-port aria-pressed="${on}" aria-label="${hint}" ${blocked?'disabled':''}>
    <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="8" width="6" height="8" rx="2"/>
    <path d="M9 12h4m4-7h-2a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h2"/>
    <rect x="17" y="3" width="4" height="4" rx="1"/><rect x="17" y="17" width="4" height="4" rx="1"/></svg>
  </button>`;
}
const systemHelp=$("ruleHelp").textContent;
// 每行图标都会随规则类型重建。新按钮和已有规则都使用与工具栏相同的
// 浮层，从当前语言词典取说明，避免溢出可滚动列表或重复浏览器原生提示。
function bindSyncHint(button) {
  if (!button) return;
  attachHint(button,()=>button.disabled?button.getAttribute('aria-label'):
    window.psT('点亮端口图标，可在本次保存时同步该条规则。'));
}
function syncRuleActions() {
  // 进入页面时不显示任何保存栏。仅编辑、排序、删除旧规则时复用同一个
  // 提交按钮，放到标题栏，避免最后一条被删除或列表收起后无法保存。
  const adding=ruleDraft.some(rule=>!savedRows.has(rule));
  const bar=$("ruleSaveBar"),button=$("saveRules");
  const target=adding?bar:$("ruleActions");
  if(button.parentElement!==target)target.append(button);
  bar.hidden=!adding;
  button.hidden=!rulesDirty;
  $("ruleNotice").hidden=!rulesDirty;
}
function ruleMessage(text) {
  $("ruleNotice").textContent=text;
  if ($("ruleSaveBar").hidden) notify(text);
}
function savedRules() {return (editingPorts?appState.portRules:appState.settings.rules) || [];}
function readRuleDraft() {
  populateRules();
  rulesDirty=false;
  $("ruleNotice").textContent="";
  renderRules();
}
// 两个范围分别保留草稿。切换、定时轮询和从实时连接跳转都不能把未提交的内容
// 混到另一个内核，保存时再按该草稿建立时的版本做冲突检查。
function switchRuleScope(ports) {
  if (savingRules || editingPorts===ports) return;
  if (rulesDirty) ruleBuffers.set(editingPorts,{draft:ruleDraft,base:ruleBase});
  else ruleBuffers.delete(editingPorts);
  editingPorts=ports;
  $("systemRuleTab").setAttribute('aria-pressed',String(!ports));
  $("portRuleTab").setAttribute('aria-pressed',String(ports));
  $("systemRulePanels").hidden=ports;
  $("savedRuleList").hidden=ports;
  $("ruleTitle").textContent=ports?'端口代理规则':'新增自定义规则';
  $("ruleHelp").textContent=ports?'按顺序匹配所有固定端口。直连会使用本机网络，代理保留各端口的出口。':systemHelp;
  const buffer=ruleBuffers.get(ports);
  if (!buffer) return readRuleDraft();
  ruleDraft=buffer.draft;
  ruleBase=buffer.base;
  markDirty();
  renderRules();
}
$("systemRuleTab").onclick=()=>switchRuleScope(false);
$("portRuleTab").onclick=()=>switchRuleScope(true);
$("resetRuleDraft").onclick=async()=>{
  if (savingRules || (rulesDirty && !await confirmInApp('重新载入规则？','放弃当前范围未保存的修改。','重新载入'))) return;
  // 读取失败或被新轮询取代时保留草稿，禁止用旧快照覆盖输入。
  savingRules=true;
  $("rulesForm").inert=$("ruleScopes").inert=true;
  try {
    if (await refresh()) {
      ruleBuffers.delete(editingPorts);
      readRuleDraft();
      notify("已重新载入规则");
    }
  } finally {savingRules=false;$("rulesForm").inert=$("ruleScopes").inert=false;}
};
function renderWorkspace() {
  $("pending").hidden = !appState.pendingRestart;
  syncRestartButtons();

  // 角标仅统计自定义规则，留空时不要让用户误以为订阅没有任何规则。
  const count = (appState.settings.rules?.length || 0)+(appState.portRules?.length || 0);
  $("ruleCount").hidden = !count;
  $("ruleCount").textContent = count;
  if (!rulesDirty && !savingRules && !$("rulesForm").contains(document.activeElement)) {
    populateRules();
    renderRules();
  }
}
function renderRules() {
  // 轮询替换旧行时不会触发 mouseleave，主动收起旧图标的提示，避免悬浮在新行上。
  const hint=$("actionHint");
  if (hint.owner?.hasAttribute("data-sync-port")) {
    hint.hidden=true;
    hint.owner=null;
  }
  const options = (choices, value) => Object.entries(choices).map(([key,text]) => `<option value="${escapeHtml(key)}" ${key===value?'selected':''}>${escapeHtml(text)}</option>`).join('');
  // 组名只用于展示。用 JSON 传递来源和 ID，组名里的引号、逗号都不会被误拆。
  const menu=appState.catalog || {};
  const fixed={direct:'直连',reject:'拒绝',drop:'丢弃',proxy:editingPorts?'端口绑定节点':'自定义规则出口'};
  const actions={};
  for(const g of (editingPorts?[]:menu.groups||[])) if(g.id.startsWith('group:'))
    actions[JSON.stringify({group:{source:menu.source,id:g.id}})]=g.name;
  function actionOptions(action){
    const value=typeof action==='string'?action:JSON.stringify({group:{source:action.group.source,id:action.group.id}});
    const choices={...actions};
    if(action.group && !(value in choices)){
      const sub=appState.subscriptions.find(s=>s.id===action.group.source);
      choices[value]=(sub?.name||'订阅已删除')+' · '+action.group.id.slice(6)+(menu.source===action.group.source?'（已失效）':'（未启用）');
    }
    const label=appState.subscriptions.find(s=>s.id===menu.source)?.name || "当前订阅";
    return options(fixed,value)+(Object.keys(choices).length?`<optgroup label="${escapeHtml(label)} · 代理组">${options(choices,value)}</optgroup>`:'');

  }
  syncRuleActions();
  const pending=[], saved=[];
  ruleDraft.forEach((rule,i)=>(!editingPorts && savedRows.has(rule)?saved:pending).push(i));
  const rows = indices => indices.map((i,order) => {
    const {kind,value,action}=ruleDraft[i];
    return `<div class="rule-row" data-index="${i}">
    <span>${String(i+1).padStart(2,'0')}</span>
    <select aria-label="匹配类型" data-field="kind">${options({domain:'精确域名',suffix:'域名后缀',cidr:'IP 网段',geoip:'GEOIP',geosite:'GEOSITE',asn:'IP-ASN',keyword:'域名关键词',...(!editingPorts && {process:'进程名'}),port:'目标端口',network:'网络协议'},kind)}</select>
    <input aria-label="匹配内容" data-field="value" value="${escapeHtml(value)}" maxlength="254" required placeholder="${ruleExample(kind)}">
    <select aria-label="动作" data-field="action">${actionOptions(action)}</select>
    ${syncButton(ruleDraft[i])}
    <button type="button" data-move="-1" aria-label="上移" ${order===0?'disabled':''}>↑</button>
    <button type="button" data-move="1" aria-label="下移" ${order===indices.length-1?'disabled':''}>↓</button>
    <button type="button" data-move="0" aria-label="删除规则">×</button></div>`;
  }).join('');
  $("ruleRows").innerHTML=rows(pending) || (editingPorts?'<p class="empty-state">没有端口规则，各端口使用自己的绑定节点。</p>':'');
  $("savedRuleCount").textContent=saved.length;
  $("savedRuleRows").innerHTML=rows(saved) || '<p>没有已保存的自定义规则。</p>';
  for (const button of $("rulesForm").querySelectorAll('[data-sync-port]')) bindSyncHint(button);
}
function markDirty() {
  // 取消勾选同步、删掉刚添加的空行或撤销编辑后不再保留虚假的脏状态。
  rulesDirty=portSelection().length>0 || JSON.stringify(ruleDraft)!==JSON.stringify(ruleBase);
  if(!rulesDirty)ruleBuffers.delete(editingPorts);
  syncRuleActions();
  $("ruleNotice").textContent=portSelection().length?'保存时将同步点亮的规则，代理组使用各端口绑定的节点。':'有未保存的修改';
}
$("addRule").onclick = () => {
  if (ruleDraft.length >= 128) return notify('最多添加 128 条规则');
  ruleDraft.push({kind:'suffix',value:'',action:'proxy'}); markDirty(); renderRules();
  $("ruleRows").lastElementChild.querySelector('input').focus();
};
// 即使用户把存在必填空项的列表收起，提交时也要展开并让浏览器定位到输入框。
$("savedRuleList").addEventListener("invalid",()=>{$("savedRuleList").open=true;},true);
$("rulesForm").oninput = ({target}) => {
  const row = target.closest('.rule-row');
  if (!row || !target.dataset.field) return;
  const rule=ruleDraft[Number(row.dataset.index)];
  rule[target.dataset.field]=target.dataset.field==='action' && target.value.startsWith('{')?JSON.parse(target.value):target.value;
  if(target.dataset.field==='kind') {
    row.querySelector('input').placeholder=ruleExample(target.value);
    if(rule.kind==='process') syncToPorts.delete(rule);
  }
  if (!editingPorts && target.dataset.field!=='value') {
    row.querySelector('[data-sync-port]').outerHTML=syncButton(rule);
    bindSyncHint(row.querySelector('[data-sync-port]'));
  }
  markDirty();
};
$("rulesForm").onclick = ({target}) => {
  const toggle=target.closest('[data-sync-port]');
  if (toggle) {
    const rule=ruleDraft[Number(toggle.closest('.rule-row').dataset.index)];
    if (editingPorts || rule.kind==='process') return;
    if (syncToPorts.has(rule)) syncToPorts.delete(rule);
    else syncToPorts.add(rule);
    toggle.setAttribute('aria-pressed',String(syncToPorts.has(rule)));
    markDirty();
    return;
  }
  if (!target.matches('button[data-move]')) return;
  const index = Number(target.closest('.rule-row').dataset.index), offset = Number(target.dataset.move);
  const row=target.closest('.rule-row');
  const block=row.parentElement;
  const next=offset<0?row.previousElementSibling:row.nextElementSibling;
  const place=Number(next?.dataset.index);
  const position=[...block.children].indexOf(row);
  if (offset) {
    if (!Number.isInteger(place)) return;
    [ruleDraft[index],ruleDraft[place]]=[ruleDraft[place],ruleDraft[index]];
  } else ruleDraft.splice(index,1);
  markDirty(); renderRules();
  // 连续移动时跟随同一条规则。到达边界后将焦点留在该行的可用控件上。
  const current=block.children[Math.min(position+offset,block.children.length-1)];
  (current?.querySelector(`button[data-move="${offset}"]:enabled`) || current?.querySelector('input') ||
    (block.id==='savedRuleRows'?$('savedRuleList').querySelector('summary'):$('addRule'))).focus();
};
$("rulesForm").onsubmit = async event => {
  event.preventDefault();
  if (savingRules || !rulesDirty) return;
  const indices=portSelection();
  // 不把另一页尚未保存的修改偷偷一起提交。先让用户处理那份草稿，
  // 当前选择仍保留，返回后可直接保存。后端会重新核对提交时的两个版本。
  if (indices.length && ruleBuffers.has(true)) {
    ruleMessage('端口代理有未保存的修改，请先保存或重新载入端口规则。');
    return;
  }
  const body={previous:ruleBase,rules:ruleDraft};
  if (indices.length) body.ports={previous:appState.portRules||[],indices};
  const direct=editingPorts?ruleDraft.some(r=>r.action==='direct'):indices.some(i=>ruleDraft[i].action==='direct');
  savingRules=true;
  $("rulesForm").inert=$("ruleScopes").inert=true;
  try {
    if (direct && !await confirmInApp('允许匹配的流量直连？','所有固定端口中命中直连规则的请求将使用本机出口 IP。','保存规则',false)) return;
    const result=await api(editingPorts?'/settings/port-rules':'/settings/rules',{method:'POST',body});
    // 先用提交回执更新本地基线，后续状态轮询即使遇到短暂断连也不会恢复旧草稿。
    if (result.rules) appState.settings.rules=result.rules;
    if (result.portRules) appState.portRules=result.portRules;
    ruleBuffers.delete(editingPorts);
    readRuleDraft();
    await refresh();
    ruleMessage(editingPorts?'已保存，端口代理将按新规则连接':
      indices.length?'已保存，点亮的规则已同步到端口代理':'已保存，适用于系统代理与 TUN 的规则模式');
  } catch(error){
    ruleMessage(error.message);
    const number=error.message.match(/^第 (\d+) 条规则/);
    if (number && !editingPorts && savedRows.has(ruleDraft[Number(number[1])-1])) $("savedRuleList").open=true;
  }
  finally {savingRules=false;$("rulesForm").inert=$("ruleScopes").inert=false;}
};
// 同一操作在仪表盘、系统页和待生效提示中共享忙碌状态。轮询不能提前解锁，
// 请求失败时也要重新读取后端，避免把已停止的端口服务显示成仍可用。
let restarting = "";
function syncRestartButtons() {
  for (const button of document.querySelectorAll("[data-restart]")) {
    const scope = button.dataset.restart, busy = restarting === scope;
    const running = scope === "system" ? hasSystem() : appState.running;
    button.disabled = !running || systemBusy || portsBusy || !!restarting;
    button.setAttribute("aria-busy",String(busy));
    const label = button.querySelector("span");
    button.dataset.label ||= label.textContent;
    label.textContent = busy ? "重启中…" : button.dataset.label;
  }
  $("restart").disabled = portsBusy || systemBusy || !!restarting || !appState.running;
}
async function restartCore(scope) {
  if (restarting || systemBusy || portsBusy) return;
  restarting = scope;
  if (scope === "system") {
    systemBusy = true;
    liveGroups = {};
    pollSerial++;
  } else portsBusy = true;
  syncPortsSwitch();
  syncTun();
  renderSystemProxy();
  try {
    await api("/cores/restart", {method:"POST", body:{scope}});
    notify(scope === "system" ? "系统内核已重启，本机入口检查通过" : "多端口内核已重启");
  } catch (error) {
    notify(error.message);
  } finally {
    if (scope === "system") systemBusy = false;
    else portsBusy = false;
    restarting = "";
    await refresh();
    syncPortsSwitch();
    syncTun();
    renderSystemProxy();
    pollGroups();
  }
}
document.querySelectorAll("[data-restart]").forEach(button => {
  button.onclick = () => restartCore(button.dataset.restart);
});
$("restart").onclick = () => restartCore("ports");
$("favoritesOnly").onclick = event => {
  const button = event.currentTarget, on = button.getAttribute('aria-pressed')!=='true';
  button.setAttribute('aria-pressed',String(on));renderNodes();
};
$("nodeRows").addEventListener('click',async event=>{
  const button=event.target.closest('[data-star]');if(!button)return;
  button.disabled=true;
  try {await api('/nodes/favorite',{method:'POST',body:{id:button.dataset.star,favorite:button.getAttribute('aria-pressed')!=='true'}}); await refresh();}
  catch(error){notify(error.message);}
  finally {button.disabled=false;}
});


function bytes(n) {
  const u=['B','KB','MB','GB','TB']; let i=0;
  while(n>=1024 && i<u.length-1){n/=1024;i++;}
  return `${n.toFixed(i && n<100 ? 1 : 0)} ${u[i]}`;
}
// 列表共用原来的进位和舍入规则。仅将固定单位单独排版，保留可复制的空格；
// 缺失的采样没有单位，不能把它显示成已测得的 0 B。
function byteReading(n) {
  if (!Number.isFinite(n)) return '—';
  const [value,unit]=bytes(n).split(' ');
  return `${value} <span class="byte-unit">${unit}</span>`;
}
refresh().then(()=>{refreshTraffic();pollGroups();});
setInterval(refreshTraffic,1000);
setInterval(() => { if (!document.hidden) refresh(); },5000);
document.addEventListener('visibilitychange',()=>{if(!document.hidden)refresh().then(()=>{refreshTraffic();pollGroups();});});

function ruleExample(kind){return ({cidr:'192.168.0.0/16',geoip:'CN',geosite:'category-ads-all',asn:'13335',keyword:'example',process:'Safari',port:'443',network:'tcp'})[kind]||'example.org';}
