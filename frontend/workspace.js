"use strict";
// 规则与普通偏好分别保存。轮询只刷新未在编辑的部分，避免覆盖尚未提交的输入。
let rulesDirty = false;
let ruleDraft = [];
function renderWorkspace() {
  $("pending").hidden = !appState.pendingRestart;
  syncRestartButtons();

  // 角标仅统计自定义规则，留空时不要让用户误以为订阅没有任何规则。
  const count = appState.settings.rules?.length || 0;
  $("ruleCount").hidden = !count;
  $("ruleCount").textContent = count;
  if (!rulesDirty) {
    ruleDraft = (appState.settings.rules || []).map(rule => ({...rule}));
    renderRules();
  }
}
function renderRules() {
  const options = (choices, value) => Object.entries(choices).map(([key,text]) => `<option value="${escapeHtml(key)}" ${key===value?'selected':''}>${escapeHtml(text)}</option>`).join('');
  // 组名只用于展示。用 JSON 传递来源和 ID，组名里的引号、逗号都不会被误拆。
  const menu=appState.catalog || {};
  const fixed={direct:'直连',reject:'拒绝',drop:'丢弃',proxy:'自定义规则出口'};
  const actions={};
  for(const g of menu.groups||[]) if(g.id.startsWith('group:'))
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
  $("ruleRows").innerHTML = ruleDraft.map(({kind, value, action}, i) => `<div class="rule-row" data-index="${i}">
    <span>${String(i+1).padStart(2,'0')}</span>
    <select aria-label="匹配类型" data-field="kind">${options({domain:'精确域名',suffix:'域名后缀',cidr:'IP 网段',geoip:'GEOIP',geosite:'GEOSITE',asn:'IP-ASN',keyword:'域名关键词',process:'进程名',port:'目标端口',network:'网络协议'},kind)}</select>
    <input aria-label="匹配内容" data-field="value" value="${escapeHtml(value)}" maxlength="254" required placeholder="${ruleExample(kind)}">
    <select aria-label="动作" data-field="action">${actionOptions(action)}</select>
    <button type="button" data-move="-1" aria-label="上移" ${i===0?'disabled':''}>↑</button>
    <button type="button" data-move="1" aria-label="下移" ${i===ruleDraft.length-1?'disabled':''}>↓</button>
    <button type="button" data-move="0" aria-label="删除规则">×</button></div>`).join('') || '<p class="empty-state">没有自定义规则，按订阅规则分流。</p>';
}
function markDirty() { rulesDirty = true; $("ruleNotice").textContent = '有未保存的修改'; }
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
  try {
    await api('/settings/rules',{method:'POST',body:ruleDraft});
    rulesDirty=false; await refresh();
    $("ruleNotice").textContent='已保存，适用于系统代理与 TUN 的规则模式';
  } catch(error){ $("ruleNotice").textContent=error.message; }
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
  button.setAttribute('aria-pressed',String(on));button.textContent=on?'★ 仅收藏':'☆ 仅收藏';renderNodes();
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
