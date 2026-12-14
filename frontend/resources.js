'use strict';
const networkFields=['ipv6','tcpConcurrent','unifiedDelay','sniff','geoAuto','guard'];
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
// 两个面板都保留在订阅页，来回查看资源不丢失尚未提交的订阅链接或文件。
const subscriptionTabs = $('subscriptionTabs').querySelectorAll('button');
function showSubscriptionSection(section) {
  for (const tab of subscriptionTabs) {
    const id = tab.getAttribute('aria-controls');
    const selected = id === section;
    tab.setAttribute('aria-pressed', String(selected));
    $(id).hidden = !selected;
  }
  const tools = section === 'subscriptionTools';
  $('subscriptionHint').textContent = tools
    ? '检查订阅配置，管理外部集合与本机地理数据库。'
    : '管理订阅来源，查看剩余流量与到期时间。';
  if (tools) renderResources();
}
for (const tab of subscriptionTabs) {
  tab.addEventListener('click', () => showSubscriptionSection(tab.getAttribute('aria-controls')));
}

let busyResource = '';
let resourceSource = '';
function renderResources() {
  const select = $('assetSource');
  const choices = appState.subscriptions.map(s => [s.id, s.name]);
  updateOptions(select, choices.length ? choices : [['', '暂无订阅']]);
  const sub = appState.subscriptions.find(s => s.id === select.value);
  // 删除订阅或切换来源时，不能在新订阅下保留上一份配置的检查结论。
  if (resourceSource !== select.value) {
    resourceSource = select.value;
    $('resourceStatus').textContent = '';
  }
  select.disabled = $('checkProfile').disabled = !!busyResource || !sub;
  const entries = sub?.assets || [];
  $('providerPanel').hidden = !entries.length;
  $('refreshAssets').hidden = !entries.some(a => a.kind === 'http');
  $('refreshAssets').disabled = !!busyResource;
  $('assetHint').textContent = !sub ? '请先在「我的订阅」中添加订阅。'
    : !entries.length ? '该订阅不含外部集合，日常使用只需刷新订阅。'
    : '检查规则与代理组配置，不改变当前线路。';
  $('assetRows').innerHTML=entries.map(a=>{
    const label=a.category==='proxy'?'代理':'规则';
    const detail=[a.behavior,a.format,a.kind,a.count?`${a.count} 项`:'',bytes(a.size),a.interval?`每 ${a.interval} 秒更新`:'手动更新'].filter(Boolean).join(' · ');
    return `<div class="asset"><span class="protocol-tag">${label}</span><div><b>${escapeHtml(a.name)}</b><small>${escapeHtml(detail)}</small></div><div class="right"><b class="${a.stale?'delay-bad':'delay-good'}">${a.stale?'更新失败 · 使用缓存':'可用'}</b><small>${formatDate(a.updated*1000,true)}</small></div>${a.kind==='http'?`<button class="button button-small" data-provider="${escapeHtml(a.name)}" data-category="${escapeHtml(a.category)}" ${busyResource?'disabled':''}>更新</button>`:''}${a.quota?.total?quotaCard(a):''}</div>`;
  }).join('');
  $('geoRows').innerHTML=Object.entries(geoLabels).map(([kind,label])=>{
    const a=appState.databases?.find(a=>a.name===kind);
    return `<div class="asset"><span class="protocol-tag">${kind}</span><div><b>${label}</b><small>${a?`${bytes(a.size)} · ${formatDate(a.updated*1000,true)} · 已校验`:'按需下载'}</small></div><button class="button button-small" data-geo="${kind}" ${busyResource?'disabled':''}>${busyResource===kind?'下载中…':a?'更新':'下载'}</button></div>`;
  }).join('');
}
// 检查和更新共用操作状态。订阅可能在等待期间被删除，旧响应不能覆盖新来源的提示。
async function runResourceTask(kind, pending, task) {
  const source = $('assetSource').value;
  const needsSubscription = kind === 'check' || kind === 'assets';
  if (busyResource || (needsSubscription && !source)) return;
  busyResource = kind;
  renderResources();
  $('resourceStatus').textContent = pending;
  try {
    const message = await task(source);
    if (source === resourceSource) $('resourceStatus').textContent = message;
  } catch (error) {
    if (source === resourceSource) $('resourceStatus').textContent = error.message;
  } finally {
    busyResource = '';
    renderResources();
  }
}

// 配置检查只校验订阅的规则和代理组，不切换实际的系统出口，也不占用固定端口。
$('checkProfile').onclick = () => runResourceTask('check', '正在用 mihomo 检查配置…', async source => {
  const result = await postData('/validate', {source});
  return result.skipped
    ? `mihomo 配置检查通过。已跳过 ${result.skipped} 项，请核对规则和代理组。`
    : 'mihomo 配置检查通过。此检查不测试节点连通性。';
});
$('assetSource').onchange = renderResources;
function syncAssets(kind, target) {
  return runResourceTask(kind, '正在下载并检查资源，请稍候…', async source => {
    const result = kind === 'assets'
      ? await postData('/subscriptions/refresh', {id: source, resourcesOnly: true, target})
      : await postData('/geo', {kind});
    await refresh();
    return result.stale ? `${result.stale} 个集合更新失败，已使用缓存。` : '资源已更新。';
  });
}
$('assetRows').onclick = event => {
  const {provider, category} = event.target.dataset;
  if (provider) syncAssets('assets', [category, provider]);
};
$('refreshAssets').onclick = () => syncAssets('assets');
$('geoRows').onclick = event => {
  if (event.target.dataset.geo) syncAssets(event.target.dataset.geo);
};

// 只在连接页请求目标信息，切换入口后废弃先前请求和计时基准，避免把两个内核的流量相减。
let liveScope='system',lastSample=null,liveBusy=false,paused=false;
function drawLive(){
  const d=lastSample||{};const rows=d.connections||[];const query=$('connectionFilter').value.trim().toLowerCase();
  $('closeAll').disabled=!rows.length;
  $('liveStats').innerHTML=[['当前连接',rows.length],['下载',bytes(d.down||0)+'/s'],['上传',bytes(d.up||0)+'/s'],['本次传输',bytes((d.download||0)+(d.upload||0))],['内核内存',bytes(d.memory||0)]].map(([key,v])=>`<div><small>${key}</small><b>${v}</b></div>`).join('');
  $('connectionRows').innerHTML=rows.filter(r=>[r.host,r.ip,r.rule,...r.route].join(' ').toLowerCase().includes(query)).map(r=>`<div class="asset connection"><div><b>${escapeHtml(r.host||r.ip)}:${escapeHtml(r.port)}</b><small>${escapeHtml([r.network,r.rule,r.route.join(' ← ')].filter(Boolean).join(' · '))}</small></div><div class="right"><b>↓ ${bytes(r.download)}</b><small>↑ ${bytes(r.upload)}</small></div><button class="button button-small" data-cut="${escapeHtml(r.id)}">断开</button></div>`).join('')||`<div class="empty-state">${d.active?'没有匹配的活动连接':liveScope==='system'?'请先开启系统代理或 TUN':'请先启动多端口代理'}</div>`;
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
  if(document.hidden||!(appState.systemProxy?.nodeId||appState.tun?.enabled)||appState.catalog?.mode==='direct'){liveGroups={};return}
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
  if(!(appState.systemProxy?.nodeId||appState.tun?.enabled))return notify('请先开启系统代理或 TUN');
  const total=pending.length;let done=0,ok=0;testingSystem=true;$('groupTest').disabled=true;
  // 限制同一时间的测量数量，减少大订阅占用带宽对延迟的干扰。
  async function work(){while(pending.length&&appState.catalog.source===source&&(appState.systemProxy?.nodeId||appState.tun?.enabled)){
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
  try{const result=await postData('/rules',{});if($('overrides').dataset.source!==result.source||!overrideDirty){$('overrides').dataset.source=result.source||'';$('overrides').value=(result.overrides||[]).join('\n');overrideDirty=false;} $('saveOverrides').disabled=!result.source||result.source==='manual';imported=(result.rules||[]).map((text,i)=>({text,index:i+1}));rulePage=0;drawRules()}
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
let overrideDirty=false;
$('overrides').oninput=()=>{overrideDirty=true};
$('saveOverrides').onclick=async()=>{
  try{await postData('/overrides',{source:$('overrides').dataset.source,text:$('overrides').value});overrideDirty=false;await refresh();await loadRules();$('overrideStatus').textContent='已保存'}catch(e){$('overrideStatus').textContent=e.message}
};
// 状态来自后端监控，托盘切换和异常退出也会反映到界面。保留最近的错误到下次操作。
let tunBusy=false, tunError='';
function syncTun(){
  if(tunBusy)return;
  const tun=appState.tun||{}, on=!!tun.enabled, btn=$('switchTun');
  const configured=appState.catalog?.mode==='direct'||appState.catalog?.groups?.length;
  btn.disabled=systemBusy||(!on&&!configured);
  btn.textContent=on?'关闭 TUN':'开启 TUN';
  btn.setAttribute('aria-pressed',String(on));
  $('tunBadge').textContent=tun.warning?'需检查':on?'已开启':'已关闭';
  $('tunBadge').classList.toggle('connected',on&&!tun.warning);
  const text=on?`${tun.device} → ${tun.uplink} · ${tun.ipv6?'IPv4 + IPv6':'IPv4'} · TCP / UDP`:
    configured?'让不读取系统代理的应用使用上方的模式与代理组。':'请先导入节点，或选择直连模式。';
  if(on)tunError='';
  $('tunStatus').textContent=tunError||tun.warning||text;
  $('tunStatus').classList.toggle('warning',!!(tunError||tun.warning));
  $('tunNote').textContent=on?'切换代理组无需重新授权。关闭系统代理不会关闭 TUN，退出应用时自动释放。':'可单独开启，需要管理员授权。启停会重连运行中的固定端口，保留原有节点和端口。';
}
$('switchTun').onclick=async()=>{
  if(tunBusy||systemBusy)return;
  const enable=!appState.tun?.enabled;
  tunBusy=true;systemBusy=true;tunError='';renderSystemProxy();
  $('switchTun').disabled=true;
  $('tunStatus').textContent=enable?'请在系统弹窗中授权，正在检查虚拟网卡和路由…':'正在释放网卡并恢复网络…';
  try{await postData('/tun',{enable});}
  catch(error){tunError=error.message;notify(tunError);}
  finally{tunBusy=false;systemBusy=false;await refresh();syncTun();}
};
// WebDAV 凭据只存在当前表单，下载的加密文件在 Rust 中校验后才能替换配置。
const backupButtons=document.querySelectorAll('[data-backup]');
for(const button of backupButtons)button.onclick=async()=>{
  const action=button.dataset.backup;
  const req={action,passphrase:$('passphrase').value};
  if(req.passphrase.length<10)return notify('备份口令至少需要 10 个字符');
  if(action==='restore'&&!$('backupFile').files.length)return notify('请先选择备份文件');
  if(['restore','pull'].includes(action)&&!confirm('用备份替换当前配置？会用本次口令在应用数据目录保留恢复前的加密快照。'))return;
  if(action==='push'&&!confirm('将加密备份上传至指定 WebDAV 文件？同名文件会被覆盖。'))return;
  if(['push','pull'].includes(action))Object.assign(req,{url:$('davUrl').value,user:$('davUser').value,password:$('davPass').value});
  backupButtons.forEach(b=>b.disabled=true);$('backupStatus').textContent='正在处理…';
  try{
    if(action==='restore')req.data=await new Promise((resolve,reject)=>{const r=new FileReader();r.onload=()=>resolve(r.result.split(',')[1]);r.onerror=()=>reject(Error('文件读取失败'));r.readAsDataURL($('backupFile').files[0])});
    const result=await postData('/backup',req);
    $('backupStatus').textContent=result.name?`已保存到下载目录 · ${result.name}`:result.saved?'备份已上传':`已恢复 ${result.count} 个节点。原配置已存至应用数据目录的 ${result.snapshot}，使用本次口令。`;
    if(result.count!=null){rulesDirty=false;settingsDirty=false;overrideDirty=false;await refresh()}
    $('passphrase').value=$('davPass').value='';
  }catch(e){$('backupStatus').textContent=e.message}finally{backupButtons.forEach(b=>b.disabled=false)}
};
