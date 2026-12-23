'use strict';
const networkFields=['ipv6','tcpConcurrent','unifiedDelay','sniff','geoAuto','guard','wakeRestart','fakeIp','dnsLog'];
const postData=(path,body)=>api(path,{method:'POST',body});
const monitor=(scope,action,id)=>postData('/monitor',{scope,action,id});
const geoLabels={GEOIP:'IP 所属国家和地区',GEOSITE:'域名分类','IP-ASN':'自治系统编号'};
// 文件从系统选择器传入。不给远程配置开放按路径读取用户磁盘的能力。
attachHint($('routeHelp'),()=>$('routeHint').textContent);
attachHint($('openGroupIcons'));
const localFiles=$('localFiles');
$('openLocalFiles').onclick=()=>{
  $('localStatus').replaceChildren();
  localFiles.showModal();
};
$('closeLocalFiles').onclick=()=>localFiles.close();
localFiles.oncancel=e=>{if($('localLoad').disabled)e.preventDefault();};
localFiles.onclose=()=>{$('localYaml').value=$('localAssets').value='';};
$('localLoad').onclick=async()=>{
  const main=$('localYaml').files[0];if(!main){$('localStatus').textContent='请先选择主配置';$('localYaml').focus();return;}
  const bundle=/\.pssub$/i.test(main.name);
  if(bundle && $('localAssets').files.length){$('localStatus').textContent='导入 .pssub 文件时无需另选附件';return;}
  const button=$('localLoad');
  const finish=subscriptionProgress($('localStatus'), '正在导入配置及附件');
  button.disabled=$('closeLocalFiles').disabled=$('localYaml').disabled=$('localAssets').disabled=$('addSubscription').disabled=true;
  try{
    const files=Object.create(null);
    for(const file of $('localAssets').files){
      if(file.name in files)throw Error('附件有同名文件，请检查配置');
      files[file.name]=await new Promise((resolve,reject)=>{const r=new FileReader();r.onload=()=>resolve(r.result.split(',')[1]);r.onerror=()=>reject(Error('附件读取失败'));r.readAsDataURL(file)});
    }
    // 包内数据只交给后端解包，避免将配置中的 URL 或其他字段展开成请求参数。
    const result=await postData('/subscriptions/local',{name:$('subscriptionName').value.trim()||main.name,text:await main.text(),files,...(bundle?{bundle:true}:{})});
    $('localYaml').value=$('localAssets').value=$('subscriptionName').value='';
    finish(`已导入 ${result.imported} 个节点`);
    localFiles.close();
    await refresh();notify(geoHint(result) || `已导入 ${result.imported} 个节点`);
  }catch(e){finish(e.message,true)}finally{button.disabled=$('closeLocalFiles').disabled=$('localYaml').disabled=$('localAssets').disabled=$('addSubscription').disabled=false}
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
    : geoHint(sub) ? geoHint(sub)
    : !entries.length ? '该订阅不含外部集合，日常使用只需刷新订阅。'
    : '检查规则与代理组配置，不改变当前线路。';
  $('assetRows').innerHTML=entries.map(a=>{
    const label=a.category==='proxy'?'代理':'规则';
    const detail=[a.behavior,a.format,a.kind,a.count?`${a.count} 项`:'',bytes(a.size),a.interval?`每 ${a.interval} 秒更新`:'手动更新'].filter(Boolean).join(' · ');
    return `<div class="asset"><span class="protocol-tag">${label}</span><div><b>${escapeHtml(a.name)}</b><small>${escapeHtml(detail)}</small></div><div class="right"><b class="${a.stale?'delay-bad':'delay-good'}">${a.stale?'更新失败 · 使用缓存':'可用'}</b><small>${formatDate(a.updated*1000,true)}</small></div>${a.kind==='http'?`<button class="button button-small" data-provider="${escapeHtml(a.name)}" data-category="${escapeHtml(a.category)}" ${busyResource?'disabled':''}>更新</button>`:''}${a.quota?.total?quotaCard(a):''}</div>`;
  }).join('');
  $('geoRows').innerHTML=Object.entries(geoLabels).map(([kind,label])=>{
    const a=appState.databases?.find(a=>a.name===kind);
    return `<div class="asset"><span class="protocol-tag">${kind}</span><div><b>${label}</b><small>${a?`${bytes(a.size)} · ${formatDate(a.updated*1000,true)} · 已校验`:sub?.missingGeo?.includes(kind)?'当前订阅规则需要下载':'按需下载'}</small></div><button class="button button-small" data-geo="${kind}" ${busyResource?'disabled':''}>${busyResource===kind?'下载中…':a?'更新':'下载'}</button></div>`;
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
      ? await reviewSubscription({id: source, resourcesOnly: true, target})
      : await postData('/geo', {kind});
    if (result.cancelled) return '已取消更新';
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

// 原始顺序是规则优先级。只对显示结果分页，检索后仍保留原行号。
let imported=[],rulePage=0,importedSequence=0;
async function loadRules(){
  const sequence=++importedSequence;
  try{
    const result=await postData('/rules',{});
    // 恢复前已发出的查询可能晚于新查询返回，即使订阅 ID 未变也必须丢弃旧结果。
    if(sequence!==importedSequence)return;
    if($('overrides').dataset.source!==result.source||!overrideDirty){$('overrides').dataset.source=result.source||'';$('overrides').value=(result.overrides||[]).join('\n');overrideDirty=false;} $('saveOverrides').disabled=!result.source||result.source==='manual'||!!result.custom;
    $('saveOverrides').closest('details').hidden=!!result.custom;
    $('importedTitle').textContent=result.custom?'当前配置的独立规则':'当前订阅的原始规则';
    $('editCompositeRules').hidden=!result.custom;
    imported=(result.rules||[]).map((text,i)=>({text,index:i+1}));rulePage=0;drawRules()}
  catch(e){if(sequence===importedSequence)$('importedCount').textContent=e.message}
}
// 只接受能无歧义转换的订阅行。复合条件、进程和外部规则集仍由订阅解释，
// 防止丢弃条件后把原本局部的直连或拒绝错误应用到所有固定端口。
function portableRule(text) {
  const [type,value,target,flag,...extra]=text.split(',').map(v=>v.trim());
  const kind=new Map([['DOMAIN','domain'],['DOMAIN-SUFFIX','suffix'],['DOMAIN-KEYWORD','keyword'],
    ['IP-CIDR','cidr'],['IP-CIDR6','cidr'],['GEOIP','geoip'],['GEOSITE','geosite'],
    ['IP-ASN','asn'],['DST-PORT','port'],['NETWORK','network']]).get(type.toUpperCase());
  if(!kind || !value || !target || extra.length || (flag!==undefined && !(kind==='cidr' && flag==='no-resolve')))return;
  if(kind==='port' && !/^\d+$/.test(value))return;
  const known=new Map([['DIRECT','direct'],['REJECT','reject'],['REJECT-DROP','drop'],['PROXY','proxy']]);
  const action=known.get(target) || (appState.catalog.groups.some(g=>g.name===target)?'proxy':null);
  if(!action)return;
  return {kind,value:kind==='network'?value.toLowerCase():value,action};
}
$('importedRules').onclick=event=>{
  const button=event.target.closest('[data-copy-rule]');
  if(!button || savingRules)return;
  const row=imported[Number(button.dataset.copyRule)-1];
  const rule=row && portableRule(row.text);
  if(!rule)return;
  switchRuleScope(true);
  if(ruleDraft.length>=128)return notify('最多添加 128 条规则');
  ruleDraft.push(rule);
  markDirty();
  renderRules();
  $('ruleNotice').textContent=rule.action==='proxy'?'已加入草稿，代理将使用端口绑定节点':'已加入端口草稿，请核对后保存';
  const field=$('ruleRows').lastElementChild.querySelector('input');
  field.focus();
  field.scrollIntoView({block:'center'});
};
function drawRules(){
  // “ai”恰好是 DOMAIN 中的两个字母。类型只按前缀检索，内容和策略
  // 仍支持子串；复合规则的内嵌类型也遵守这一约定。整行粘贴照常检索。
  const search=$('filterRules').value.trim().toLowerCase();
  const rows=imported.filter(({text})=>{
    const line=text.toLowerCase();
    if (!search || search.includes(',')) return line.includes(search);
    const comma=line.indexOf(',');
    if (comma<0) return line.includes(search);
    if (line.slice(0,comma).startsWith(search)) return true;
    const content=line.slice(comma+1);
    return /^(and|or|not|sub-rule),/.test(line)
      ? content.replace(/\(([a-z][a-z0-9-]*),/g,(_,type)=>type.startsWith(search)?'('+type+',':'(').includes(search)
      : content.includes(search);
  });
  const pages=Math.max(1,Math.ceil(rows.length/40));
  $('importedCount').textContent=`匹配 ${rows.length} / ${imported.length} 条 · 已导入 ${appState.catalog?.rules||0} 条`;
  $('importedRules').innerHTML=rows.slice(rulePage*40,rulePage*40+40).map(r=>`<div class="asset"><small>${r.index}</small><div>${escapeHtml(r.text)}</div>${portableRule(r.text)?`<button class="link-button" data-copy-rule="${r.index}">加入端口规则</button>`:''}</div>`).join('')||'<div class="empty-state">暂无匹配规则</div>';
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
  const tun=appState.tun||{}, on=!!tun.enabled, btn=$('dashTun');
  const configured=appState.catalog?.mode==='direct'||appState.catalog?.groups?.length;
  btn.disabled=systemBusy||(!on&&!configured);
  btn.setAttribute('aria-checked',String(on));
  $('tunBadge').textContent=tun.warning?'需检查':on?'已开启':'已关闭';
  $('tunBadge').classList.toggle('connected',on&&!tun.warning);
  const text=on?`${tun.device} → ${tun.uplink} · ${tun.ipv6?'IPv4 + IPv6':'IPv4'} · TCP / UDP`:
    configured?'接管不读取系统代理的应用和 UDP 流量。':'请先导入节点，或选择直连模式。';
  if(on)tunError='';
  $('tunStatus').textContent=tunError||tun.warning||text;
  $('tunStatus').classList.toggle('warning',!!(tunError||tun.warning));
  $('tunStatus').hidden=!(tunError||tun.warning);
  const t=window.psT || (value=>value);
  btn.title=t(text)+' '+t(on?'切换代理组无需重新授权。关闭系统代理不会关闭 TUN，退出应用时自动释放。':(appState.platform==='macos'?'授权方式可在「应用设置 → macOS 网络服务」查看。':'需要管理员授权。')+'启停会重连固定端口。');
}
$('dashTun').onclick=async()=>{
  if(tunBusy||systemBusy)return;
  const enable=!appState.tun?.enabled;
  tunBusy=true;systemBusy=true;tunError='';liveGroups={};pollSerial++;renderSystemProxy();
  $('dashTun').disabled=true;
  $('tunStatus').hidden=false;
  $('tunBadge').textContent='切换中…';
  $('tunStatus').textContent=enable?'正在检查虚拟网卡和路由…':'正在释放网卡并恢复网络…';
  try{await postData('/tun',{enable});}
  catch(error){tunError=error.message;notify(tunError);}
  finally{tunBusy=false;systemBusy=false;await refresh();syncTun();pollGroups();}
};
// WebDAV 凭据只存在当前表单，下载的加密文件在 Rust 中校验后才能替换配置。
const backupButtons=document.querySelectorAll('[data-backup]');
for(const button of backupButtons)button.onclick=async()=>{
  const action=button.dataset.backup;
  const req={action,passphrase:$('passphrase').value};
  // 和 Rust 的 chars().count()、加密文件上限保持一致。先检查再读文件，
  // 避免选错超过限制的文件后还要为它分配完整的 Base64 字符串。
  const file=$('backupFile').files[0];
  if([...req.passphrase].length<10)return notify('备份口令至少需要 10 个字符');
  if(action==='restore'&&!file)return notify('请先选择备份文件');
  if(action==='restore'&&file.size>64*1024*1024)return notify('备份超过 64 MiB');
  // 沿用应用内确认框。WebView 不显示系统 confirm 时，仍可明确选择取消或继续。
  if(['restore','pull'].includes(action)&&!await confirmInApp('加密备份与恢复','用备份替换当前配置？会用本次口令在应用数据目录保留恢复前的加密快照。',button.textContent))return;
  if(action==='push'&&!await confirmInApp('上传备份','将加密备份上传至指定 WebDAV 文件？同名文件会被覆盖。','上传备份'))return;
  if(['push','pull'].includes(action))Object.assign(req,{url:$('davUrl').value,user:$('davUser').value,password:$('davPass').value});
  backupButtons.forEach(b=>b.disabled=true);$('backupStatus').textContent='正在处理…';
  try{
    if(action==='restore')req.data=await new Promise((resolve,reject)=>{const r=new FileReader();r.onload=()=>resolve(r.result.split(',')[1]);r.onerror=()=>reject(Error('文件读取失败'));r.readAsDataURL(file)});
    const result=await postData('/backup',req);
    $('backupStatus').textContent=result.name?`已保存到下载目录 · ${result.name}`:result.saved?'备份已上传':`已恢复 ${result.count} 个节点。原配置已存至应用数据目录的 ${result.snapshot}，使用本次口令。`;
    if(result.count!=null){
      // 只有后端完成加密快照和状态替换后才清草稿。另一规则范围、已勾选节点和
      // PAC 脚本都可能仍引用旧配置，不能让用户日后误把旧值保存到恢复后的订阅。
      ruleBuffers.clear();
      picked.clear();
      rulesDirty=settingsDirty=overrideDirty=false;
      ++importedSequence;
      imported=[];
      rulePage=0;
      drawRules();
      $('saveOverrides').disabled=true;
      $('overrides').value=$('overrides').dataset.source=$('overrideStatus').textContent='';
      pacDraft=pacLoaded=false;
      $('pacScript').value='';
      $('pacNotice').textContent='';
      $('backupFile').value='';
      if(result.missingGeo?.length){
        // 分开两个文本节点，恢复回执和缺库提示都能在切换语言时独立翻译。
        $('backupStatus').append(document.createElement('br'),
          `请到「订阅 → 资源与检查」下载 ${result.missingGeo.join('、')}，补齐后才能启用相关规则。`);
      }
      if(await refresh())readRuleDraft();
      if($('view-routing').classList.contains('active'))await loadRules();
      if($('pacPanel').open)void requestPac(null);
    }
    $('passphrase').value=$('davPass').value='';
  }catch(e){$('backupStatus').textContent=e.message}finally{backupButtons.forEach(b=>b.disabled=false)}
};
