"use strict";
// 规则与普通偏好分别保存。轮询只刷新未在编辑的部分，避免覆盖尚未提交的输入。
let rulesDirty = false;
let ruleDraft = [];
function renderWorkspace() {
  $("pending").hidden = !appState.pendingRestart;
  $("restart").disabled = false;

  // 角标仅统计自定义规则，留空时不要让用户误以为订阅没有任何规则。
  const count = appState.settings.rules?.length || 0;
  $("ruleCount").hidden = !count;
  $("ruleCount").textContent = count;
  if (!rulesDirty) {
    ruleDraft = (appState.settings.rules || []).map(rule => ({...rule}));
    renderRules();
  }
  if (!appState.running) showTraffic({});
}
function renderRules() {
  const options = (choices, value) => Object.entries(choices).map(([key,text]) => `<option value="${key}" ${key===value?'selected':''}>${text}</option>`).join('');
  $("ruleRows").innerHTML = ruleDraft.map(({kind, value, action}, i) => `<div class="rule-row" data-index="${i}">
    <span>${String(i+1).padStart(2,'0')}</span>
    <select aria-label="匹配类型" data-field="kind">${options({domain:'精确域名',suffix:'域名后缀',cidr:'IP 网段',geoip:'GEOIP',geosite:'GEOSITE',asn:'IP-ASN',keyword:'域名关键词',process:'进程名',port:'目标端口',network:'网络协议'},kind)}</select>
    <input aria-label="匹配内容" data-field="value" value="${escapeHtml(value)}" maxlength="254" required placeholder="${ruleExample(kind)}">
    <select aria-label="动作" data-field="action">${options({direct:'直连',reject:'拒绝',proxy:'默认出口'},action)}</select>
    <button type="button" data-move="-1" aria-label="上移" ${i===0?'disabled':''}>↑</button>
    <button type="button" data-move="1" aria-label="下移" ${i===ruleDraft.length-1?'disabled':''}>↓</button>
    <button type="button" data-move="0" aria-label="删除规则">×</button></div>`).join('') || '<p class="empty-state">没有自定义规则，使用订阅规则和默认出口。</p>';
}
function markDirty() { rulesDirty = true; $("ruleNotice").textContent = '有未保存的修改'; }
$("addRule").onclick = () => {
  if (ruleDraft.length >= 128) return notify('最多添加 128 条规则');
  ruleDraft.push({kind:'suffix',value:'',action:'proxy'}); markDirty(); renderRules();
  $("ruleRows").lastElementChild.querySelector('input').focus();
};
$("ruleRows").oninput = ({target}) => {
  const row = target.closest('.rule-row');
  ruleDraft[Number(row.dataset.index)][target.dataset.field]=target.value;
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
    await api('/settings',{method:'POST',body:{...appState.settings,rules:ruleDraft}});
    rulesDirty=false; await refresh();
    $("ruleNotice").textContent='已保存，适用于系统代理与 TUN 的规则模式';
  } catch(error){ $("ruleNotice").textContent=error.message; }
};
$("restart").onclick = async () => {
  $("restart").disabled=true;
  try { await api('/start',{method:'POST',body:{}}); notify('已应用新的端口设置'); }
  catch(error){notify(error.message);} finally {await refresh();}
};
$("favoritesOnly").onclick = event => {
  const button = event.currentTarget, on = button.getAttribute('aria-pressed')!=='true';
  button.setAttribute('aria-pressed',String(on));button.textContent=on?'★ 仅收藏':'☆ 仅收藏';picked.clear();renderNodes();
};
$("nodeRows").addEventListener('click',async event=>{
  const button=event.target.closest('[data-star]');if(!button)return;
  button.disabled=true;
  try {await api('/nodes/favorite',{method:'POST',body:{id:button.dataset.star,favorite:button.getAttribute('aria-pressed')!=='true'}}); await refresh();}
  catch(error){notify(error.message);button.disabled=false;}
});

const historyPoints = [];
function bytes(n) {
  const u=['B','KB','MB','GB','TB']; let i=0;
  while(n>=1024 && i<u.length-1){n/=1024;i++;}
  return `${n.toFixed(i && n<100 ? 1 : 0)} ${u[i]}`;
}
function showTraffic(data) {
  const valid=appState.running && data.available;
  if(!valid) historyPoints.length=0;
  else {
    historyPoints.push(data); if(historyPoints.length>60)historyPoints.shift();
  }
  const peak=Math.max(1,...historyPoints.map(p=>Math.max(p.up,p.down)));
  for(const key of ['up','down']) {
    $(`${key}loadRate`).textContent=valid?`${bytes(data[key])}/s`:'—';
    $(`${key}loadTotal`).textContent=valid?`累计 ${bytes(data[key+'loadTotal'])}`:'累计 —';
    $(`${key}Line`).setAttribute('points',historyPoints.map((p,i)=>`${(60-historyPoints.length+i)*320/59},${50-45*p[key]/peak}`).join(' '));
  }
  $("trafficNote").textContent=valid?'多端口代理 · 最近 60 次采样':appState.running?'正在读取流量…':'启动多端口代理后显示实时流量';
}
let sampling=false;
async function refreshTraffic() {
  if (sampling || document.hidden || !appState.running || !$("view-dashboard").classList.contains('active')) return;
  sampling=true;
  try { showTraffic(await api('/traffic')); } catch {showTraffic({});} finally {sampling=false;}
}
refresh().then(refreshTraffic);
setInterval(refreshTraffic,1000);
setInterval(() => { if (!document.hidden) refresh(); },5000);
document.addEventListener('visibilitychange',()=>{if(!document.hidden)refresh().then(refreshTraffic);});

function ruleExample(kind){return ({cidr:'192.168.0.0/16',geoip:'CN',geosite:'category-ads-all',asn:'13335',keyword:'example',process:'Safari',port:'443',network:'tcp'})[kind]||'example.org';}
