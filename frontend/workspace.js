"use strict";
// 规则与普通偏好分别保存。轮询只刷新未在编辑的部分，避免覆盖尚未提交的输入。
let rulesDirty = false;
let ruleDraft = [], editingPorts=false, savingRules=false, portBase=[];
const ruleBuffers=new Map();
const systemHelp=$("ruleHelp").textContent;
const systemNotice=$("ruleNotice").textContent;
const portNotice='适用于全部固定端口，未匹配的流量仍走各自的节点。';
function savedRules() {return (editingPorts?appState.portRules:appState.settings.rules) || [];}
function readRuleDraft() {
  ruleDraft=savedRules().map(rule=>({...rule}));
  if (editingPorts) portBase=savedRules().map(rule=>({...rule}));
  rulesDirty=false;
  $("ruleNotice").textContent=editingPorts?portNotice:systemNotice;
  renderRules();
}
// 两个范围分别保留草稿。切换、定时轮询和从实时连接跳转都不能把未提交的内容
// 混到另一个内核，保存时再按该草稿建立时的版本做冲突检查。
function switchRuleScope(ports) {
  if (savingRules || editingPorts===ports) return;
  if (rulesDirty) ruleBuffers.set(editingPorts,{draft:ruleDraft,base:portBase});
  else ruleBuffers.delete(editingPorts);
  editingPorts=ports;
  $("systemRuleTab").setAttribute('aria-pressed',String(!ports));
  $("portRuleTab").setAttribute('aria-pressed',String(ports));
  $("systemRulePanels").hidden=ports;
  $("copyPortRules").hidden=ports;
  $("ruleTitle").textContent=ports?'端口代理规则':'自定义规则';
  $("ruleHelp").textContent=ports?'按顺序匹配所有固定端口。直连会使用本机网络，代理保留各端口的出口。':systemHelp;
  const buffer=ruleBuffers.get(ports);
  if (!buffer) return readRuleDraft();
  ruleDraft=buffer.draft;
  portBase=buffer.base;
  markDirty();
  renderRules();
}
$("systemRuleTab").onclick=()=>switchRuleScope(false);
$("portRuleTab").onclick=()=>switchRuleScope(true);
$("resetRuleDraft").onclick=async()=>{
  if (await confirmInApp('重新载入规则？','放弃当前范围未保存的修改。','重新载入')) {
    await refresh();
    readRuleDraft();
  }
};
$("copyPortRules").onclick=async()=>{
  if (savingRules || editingPorts || !$("rulesForm").reportValidity()) return;
  // 系统代理组只在当前订阅中有效。复制前明示转换方式，进程规则无法穿过回环转发器。
  const compatible=ruleDraft.filter(r=>r.kind!=='process');
  if (!compatible.length) return notify('没有可用于端口代理的规则');
  const next=compatible.map(r=>({...r,action:r.action.group?'proxy':r.action}));
  const summary='复制当前自定义规则，替换端口规则草稿。代理组改为各端口的绑定节点，跳过进程规则。检查后点击保存才会生效。';
  if (!await confirmInApp('应用到端口代理？',summary,'预览端口规则',false)) return;
  switchRuleScope(true);
  ruleDraft=next;
  portBase=(appState.portRules||[]).map(rule=>({...rule}));
  markDirty();
  renderRules();
  $("ruleNotice").textContent=`已复制 ${next.length} 条，请核对后保存`;
};
function renderWorkspace() {
  $("pending").hidden = !appState.pendingRestart;
  syncRestartButtons();

  // 角标仅统计自定义规则，留空时不要让用户误以为订阅没有任何规则。
  const count = (appState.settings.rules?.length || 0)+(appState.portRules?.length || 0);
  $("ruleCount").hidden = !count;
  $("ruleCount").textContent = count;
  if (!rulesDirty && !savingRules && !$("ruleRows").contains(document.activeElement)) {
    if (editingPorts) portBase=savedRules().map(rule=>({...rule}));
    ruleDraft = savedRules().map(rule => ({...rule}));
    renderRules();
  }
}
function renderRules() {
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
  $("copyPortRules").disabled=!ruleDraft.length;
  $("resetRuleDraft").hidden=!rulesDirty;
  $("ruleRows").innerHTML = ruleDraft.map(({kind, value, action}, i) => `<div class="rule-row" data-index="${i}">
    <span>${String(i+1).padStart(2,'0')}</span>
    <select aria-label="匹配类型" data-field="kind">${options({domain:'精确域名',suffix:'域名后缀',cidr:'IP 网段',geoip:'GEOIP',geosite:'GEOSITE',asn:'IP-ASN',keyword:'域名关键词',...(!editingPorts && {process:'进程名'}),port:'目标端口',network:'网络协议'},kind)}</select>
    <input aria-label="匹配内容" data-field="value" value="${escapeHtml(value)}" maxlength="254" required placeholder="${ruleExample(kind)}">
    <select aria-label="动作" data-field="action">${actionOptions(action)}</select>
    <button type="button" data-move="-1" aria-label="上移" ${i===0?'disabled':''}>↑</button>
    <button type="button" data-move="1" aria-label="下移" ${i===ruleDraft.length-1?'disabled':''}>↓</button>
    <button type="button" data-move="0" aria-label="删除规则">×</button></div>`).join('') || (editingPorts?'<p class="empty-state">没有端口规则，各端口使用自己的绑定节点。</p>':'<p class="empty-state">没有自定义规则，按订阅规则分流。</p>');
}
function markDirty() { rulesDirty = true; $("resetRuleDraft").hidden=false; $("ruleNotice").textContent = '有未保存的修改'; }
$("addRule").onclick = () => {
  if (ruleDraft.length >= 128) return notify('最多添加 128 条规则');
  ruleDraft.push({kind:'suffix',value:'',action:'proxy'}); markDirty(); renderRules();
  $("ruleRows").lastElementChild.querySelector('input').focus();
};
$("ruleRows").oninput = ({target}) => {
  const row = target.closest('.rule-row');
  ruleDraft[Number(row.dataset.index)][target.dataset.field]=target.dataset.field==='action' && target.value.startsWith('{')?JSON.parse(target.value):target.value;
  if(target.dataset.field==='kind') row.querySelector('input').placeholder=ruleExample(target.value);
  markDirty();
};
$("ruleRows").onclick = ({target}) => {
  if (!target.matches('button[data-move]')) return;
  const index = Number(target.closest('.rule-row').dataset.index), offset = Number(target.dataset.move);
  const [rule] = ruleDraft.splice(index,1);
  if (offset) ruleDraft.splice(index+offset,0,rule);
  markDirty(); renderRules();
};
$("rulesForm").onsubmit = async event => {
  event.preventDefault();
  if (savingRules) return;
  if (editingPorts && ruleDraft.some(r=>r.action==='direct') &&
      !await confirmInApp('允许匹配的流量直连？','所有固定端口中命中直连规则的请求将使用本机出口 IP。','保存端口规则',false)) return;
  savingRules=true;
  $("rulesForm").inert=$("ruleScopes").inert=true;
  try {
    if (editingPorts) {
      await api('/settings/port-rules',{method:'POST',body:{previous:portBase,rules:ruleDraft}});
    } else await api('/settings/rules',{method:'POST',body:ruleDraft});
    ruleBuffers.delete(editingPorts);
    rulesDirty=false;
    await refresh();
    readRuleDraft();
    $("ruleNotice").textContent=editingPorts?'已保存，端口代理将按新规则连接':'已保存，适用于系统代理与 TUN 的规则模式';
  } catch(error){ $("ruleNotice").textContent=error.message; }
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
refresh().then(()=>{refreshTraffic();pollGroups();});
setInterval(refreshTraffic,1000);
setInterval(() => { if (!document.hidden) refresh(); },5000);
document.addEventListener('visibilitychange',()=>{if(!document.hidden)refresh().then(()=>{refreshTraffic();pollGroups();});});

function ruleExample(kind){return ({cidr:'192.168.0.0/16',geoip:'CN',geosite:'category-ads-all',asn:'13335',keyword:'example',process:'Safari',port:'443',network:'tcp'})[kind]||'example.org';}
