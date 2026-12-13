'use strict';
const networkFields=['ipv6','tcpConcurrent','unifiedDelay','sniff','geoAuto'];
const postData=(path,body)=>api(path,{method:'POST',body});
const monitor=(scope,action,id)=>postData('/monitor',{scope,action,id});
const geoLabels={GEOIP:'IP 所属国家和地区',GEOSITE:'域名分类','IP-ASN':'自治系统编号'};
// 文件从系统选择器传入。不给远程配置开放按路径读取用户磁盘的能力。
$('localLoad').onclick=async()=>{
  const main=$('localYaml').files[0];if(!main)return notify('请先选择主配置');
  const button=$('localLoad');button.disabled=true;
  try{
    const files=Object.create(null);
    for(const file of $('localAssets').files){
      if(files[file.name])throw Error('附件有同名文件，请检查配置');
      files[file.name]=await new Promise((resolve,reject)=>{const r=new FileReader();r.onload=()=>resolve(r.result.split(',')[1]);r.onerror=()=>reject(Error('附件读取失败'));r.readAsDataURL(file)});
    }
    const result=await postData('/subscriptions/local',{name:$('subscriptionName').value.trim()||main.name,text:await main.text(),files});
    $('localYaml').value=$('localAssets').value=$('subscriptionName').value='';
    await refresh();notify(`已导入 ${result.imported} 个节点`);
  }catch(e){notify(e.message)}finally{button.disabled=false}
};
let busyResource='';
function renderResources(){
  const select=$('assetSource');updateOptions(select,appState.subscriptions.map(s=>[s.id,s.name]));
  const sub=appState.subscriptions.find(s=>s.id===select.value);
  const entries=sub?.assets||[];
  $('refreshAssets').disabled=!!busyResource||!entries.some(a=>a.kind==='http');
  $('assetRows').innerHTML=entries.map(a=>{
    const label=a.category==='proxy'?'代理':'规则';
    const detail=[a.behavior,a.format,a.kind,a.count?`${a.count} 项`:'',bytes(a.size),a.interval?`每 ${a.interval} 秒更新`:'手动更新'].filter(Boolean).join(' · ');
    return `<div class="asset"><span class="protocol-tag">${label}</span><div><b>${escapeHtml(a.name)}</b><small>${escapeHtml(detail)}</small></div><div class="right"><b class="${a.stale?'delay-bad':'delay-good'}">${a.stale?'更新失败 · 使用缓存':'可用'}</b><small>${formatDate(a.updated*1000,true)}</small></div>${a.quota?.total?quotaCard(a):''}</div>`;
  }).join('')||'<p class="empty-state">当前订阅没有外部集合。旧订阅可在订阅管理中刷新。</p>';
  $('geoRows').innerHTML=Object.entries(geoLabels).map(([kind,label])=>{
    const a=appState.databases?.find(a=>a.name===kind);
    return `<div class="asset"><span class="protocol-tag">${kind}</span><div><b>${label}</b><small>${a?`${bytes(a.size)} · ${formatDate(a.updated*1000,true)} · 已校验`:'按需下载'}</small></div><button class="button button-small" data-geo="${kind}" ${busyResource?'disabled':''}>${busyResource===kind?'下载中…':a?'更新':'下载'}</button></div>`;
  }).join('');
}
$('assetSource').onchange=renderResources;
async function syncAssets(kind){
  if(busyResource)return;
  busyResource=kind;renderResources();$('resourceStatus').textContent='正在下载并检查资源，请稍候…';
  try{
    const result=kind==='assets'?await postData('/subscriptions/refresh',{id:$('assetSource').value,resourcesOnly:true}):await postData('/geo',{kind});
    $('resourceStatus').textContent=result.stale?`${result.stale} 个集合更新失败，已使用缓存。`:'资源已更新。';
    await refresh();
  }catch(e){$('resourceStatus').textContent=e.message}finally{busyResource='';renderResources()}
}
$('refreshAssets').onclick=()=>syncAssets('assets');
$('geoRows').onclick=e=>{if(e.target.dataset.geo)syncAssets(e.target.dataset.geo)};

// 只在连接页请求目标信息，切换入口后废弃先前请求和计时基准，避免把两个内核的流量相减。
let liveScope='system',lastSample=null,liveBusy=false,paused=false;
function drawLive(){
  const d=lastSample||{};const rows=d.connections||[];const query=$('connectionFilter').value.trim().toLowerCase();
  $('closeAll').disabled=!rows.length;
  $('liveStats').innerHTML=[['当前连接',rows.length],['下载',bytes(d.down||0)+'/s'],['上传',bytes(d.up||0)+'/s'],['本次传输',bytes((d.download||0)+(d.upload||0))],['内核内存',bytes(d.memory||0)]].map(([key,v])=>`<div><small>${key}</small><b>${v}</b></div>`).join('');
  $('connectionRows').innerHTML=rows.filter(r=>[r.host,r.ip,r.rule,...r.route].join(' ').toLowerCase().includes(query)).map(r=>`<div class="asset connection"><div><b>${escapeHtml(r.host||r.ip)}:${escapeHtml(r.port)}</b><small>${escapeHtml([r.network,r.rule,r.route.join(' ← ')].filter(Boolean).join(' · '))}</small></div><div class="right"><b>↓ ${bytes(r.download)}</b><small>↑ ${bytes(r.upload)}</small></div><button class="button button-small" data-cut="${escapeHtml(r.id)}">断开</button></div>`).join('')||`<div class="empty-state">${d.active?'没有匹配的活动连接':liveScope==='system'?'请先开启系统代理':'请先启动分流端口'}</div>`;
}
async function pollConnections(){
  if(paused||liveBusy||document.hidden||!$('view-connections').classList.contains('active'))return;
  liveBusy=true;const scope=liveScope;
  try{
    const d=await monitor(scope,'list');if(scope!==liveScope||paused)return;
    d.time=performance.now();if(d.active&&lastSample?.active){const interval=Math.max(.01,(d.time-lastSample.time)/1000);d.down=Math.max(0,d.download-lastSample.download)/interval;d.up=Math.max(0,d.upload-lastSample.upload)/interval}
    lastSample=d;drawLive();
  }catch(e){$('connectionRows').textContent=e.message}finally{liveBusy=false}
}
$('connectionScopes').onclick=e=>{if(!e.target.dataset.scopeId)return;liveScope=e.target.dataset.scopeId;lastSample=null;paused=false;$('pauseLive').textContent='暂停刷新';for(const b of $('connectionScopes').children)b.setAttribute('aria-pressed',String(b===e.target));drawLive();pollConnections()};
$('connectionFilter').oninput=drawLive;
$('pauseLive').onclick=()=>{paused=!paused;$('pauseLive').textContent=paused?'恢复刷新':'暂停刷新';pollConnections()};
async function disconnect(id){try{await monitor(liveScope,id?'close':'clear',id);paused=false;$('pauseLive').textContent='暂停刷新';await pollConnections()}catch(e){notify(e.message)}}
$('connectionRows').onclick=e=>{if(e.target.dataset.cut)disconnect(e.target.dataset.cut)};
$('closeAll').onclick=()=>{if(confirm('断开当前入口的所有活动连接？'))disconnect()};
setInterval(pollConnections,1500);

// 自动组的实际选择来自运行中的内核，和手动配置分开，防止轮询改变用户偏好。
let liveGroups={},testingSystem=false;
async function pollGroups(){
  if(document.hidden||!appState.systemProxy?.nodeId||appState.catalog?.mode==='direct'){liveGroups={};return}
  if(!$('view-system').classList.contains('active')&&!$('view-dashboard').classList.contains('active'))return;
  try{const data=await monitor('system','groups');if(data.source===appState.catalog.source){liveGroups=data;renderSystemProxy()}}catch{liveGroups={}}
}
setInterval(pollGroups,4500);
$('sortDelay').onchange=renderSystemProxy;
$('groupTest').onclick=async()=>{
  if(testingSystem)return;
  const source=appState.catalog.source;
  const ids=new Set(appState.nodes.map(n=>n.id));
  const pending=[...new Set([...document.querySelectorAll('#groupList [data-member]')].map(b=>b.dataset.member).filter(id=>ids.has(id)))];
  if(!pending.length)return notify('请先展开要测试的代理组');
  if(!appState.systemProxy?.nodeId)return notify('请先开启系统代理');
  const total=pending.length;let done=0,ok=0;testingSystem=true;$('groupTest').disabled=true;
  // 限制同一时间的测量数量，减少大订阅占用带宽对延迟的干扰。
  async function work(){while(pending.length&&appState.catalog.source===source&&appState.systemProxy?.nodeId){
    const id=pending.shift();let delay=0;
    try{delay=(await monitor('system','test',id)).delay||0;if(delay)ok++}catch{}
    if(appState.catalog.source!==source)break;
    if(liveGroups.source!==source)liveGroups={source,delays:{}};
    (liveGroups.delays??={})[id]=delay;
    $('testState').textContent=`已测试 ${++done} / ${total} · 连通 ${ok}`;
  }}
  await Promise.all(Array.from({length:6},work));testingSystem=false;$('groupTest').disabled=false;renderSystemProxy();
};

// 原始顺序是规则优先级。只对显示结果分页，检索后仍保留原行号。
let imported=[],rulePage=0;
async function loadRules(){
  try{const result=await postData('/rules',{});imported=(result.rules||[]).map((text,i)=>({text,index:i+1}));rulePage=0;drawRules()}
  catch(e){$('importedCount').textContent=e.message}
}
function drawRules(){
  const search=$('filterRules').value.toLowerCase();const rows=imported.filter(r=>r.text.toLowerCase().includes(search));
  const pages=Math.max(1,Math.ceil(rows.length/40));
  $('importedCount').textContent=`匹配 ${rows.length} / ${imported.length} 条 · 已导入 ${appState.catalog?.rules||0} 条`;
  $('importedRules').innerHTML=rows.slice(rulePage*40,rulePage*40+40).map(r=>`<div class="asset"><small>${r.index}</small><div>${escapeHtml(r.text)}</div></div>`).join('')||'<div class="empty-state">暂无匹配规则</div>';
  $('prevRules').disabled=rulePage===0;$('nextRules').disabled=rulePage+1>=pages;$('rulePage').textContent=`${rulePage+1} / ${pages}`;
}
$('filterRules').oninput=()=>{rulePage=0;drawRules()};
$('prevRules').onclick=()=>{rulePage--;drawRules()};$('nextRules').onclick=()=>{rulePage++;drawRules()};
