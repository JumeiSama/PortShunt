'use strict';
// 每个请求都携带入口和版本号。切换入口、断开或暂停后，之前的响应不再有权改写当前列表。
let liveScope='system', liveRevision=0, liveBusy=false, paused=false, hovering=false, liveLimit=100;
let liveData=null, detail=null;
const detailDialog=$('connectionDetail');
const liveRows=$('connectionRows');
const onPage=view=>!document.hidden && $('view-'+view).classList.contains('active');
const selectedValue=(id,key)=>$(id).querySelector('[aria-pressed=true]').dataset[key];
function monitorSegments(id,key,onSelect){
  $(id).onclick=e=>{
    const pick=e.target.closest('button');
    if(!pick?.dataset[key] || pick.disabled)return;
    for(const button of $(id).children)button.setAttribute('aria-pressed',String(button===pick));
    onSelect(pick.dataset[key]);
  };
}
// 查询只做大小写无关的文本比较，避免用户输入的正则表达式让周期刷新卡顿。
// 双引号内保留空格，未知字段按普通文本处理，粘贴 IPv6 地址或 host:port 时不会误拆。
const monitorText = text=>window.psT?.(text)||text;
const requestState = ()=>selectedValue('requestState','state');
const stateText = status=>monitorText({active:'活动',ended:'已结束',failed:'失败'}[status]);
const asText = value=>String(value??'').toLowerCase();
const observedTime = r=>r.at||Date.parse(r.start)||r.firstSeen||0;
const durationMs = r=>r.status==='failed'?NaN:(r.endedBy?r.lastSeen:liveData?.when)-Date.parse(r.start);
const shortTime = at=>Number.isFinite(at)&&at>0?new Date(at).toLocaleTimeString():'—';
// 由系统地区决定日期顺序和 12/24 小时制。毫秒必须跟在秒后，不能拼在 AM/PM 后面。
// 较旧的 WebView 可能忽略 fractionalSecondDigits，此时只补在 second 对应的位置。
const timelineClock = new Intl.DateTimeFormat(undefined,{
  year:'numeric',month:'numeric',day:'numeric',hour:'numeric',minute:'2-digit',second:'2-digit',fractionalSecondDigits:3
});
function fullTime(at){
  if(!Number.isFinite(at)||at<=0)return '—';
  if(timelineClock.resolvedOptions().fractionalSecondDigits===3)return timelineClock.format(at);
  const suffix='.'+String(at%1000).padStart(3,'0');
  return timelineClock.formatToParts(at).map(part=>part.type==='second'?part.value+suffix:part.value).join('');
}
function elapsed(row){
  const age=durationMs(row)/1000;
  if(!Number.isFinite(age)||age<0)return '—';
  const sec=Math.floor(age), min=Math.floor(sec/60);
  return (row.endedBy?'≥ ':'')+(min>=60?Math.floor(min/60)+' h '+min%60+' min':min?min+' min '+sec%60+' s':sec+' s');
}
function targetLabel(r){
  if(r.target)return r.target;
  const name=r.host||r.ip||monitorText('未知目标');
  return (name.includes(':')?'['+name+']':name)+(r.port?':'+r.port:'');
}
const ruleLabel=r=>[r.rule,r.payload].filter(Boolean).join(' · ')||monitorText('未提供');
function appLabel(r){
  const name=r.app||monitorText('未识别');
  // 间距跟随整句模板。名称是用户数据，放在翻译之后插入，保留其中的中文及 $ 等字符。
  return r.inferred?monitorText('{0}（推断）').replace('{0}',()=>name):name;
}
const routeLabel=r=>r.route.slice().reverse().join(' → ')||monitorText(r.status==='active'?'等待选路':'未提供');
// 所有备用图标都由本地路径绘制。先按用途区分浏览器、网络守护进程与终端工具，
// 其余应用稳定映射到不同轮廓，换排序或换日期不会变色。名称永远不进入 SVG。
const appGlyphs=[
  [/nsurlsessiond|download|aria2|wget/i,'#168778','M12 4v11m-5-5 5 5 5-5M4 15v4h16v-4'],
  [/chrome|edge|safari|firefox|browser|浏览器/i,'#276ad2','M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M4 12h16M12 3q-8 9 0 18 8-9 0-18'],
  [/^(gh|git|github|gitlab|sourcetree)(\.exe)?$/i,'#7755bd','M6 8v8m0-8a2.4 2.4 0 1 0 0-4.8A2.4 2.4 0 0 0 6 8m0 8a2.4 2.4 0 1 0 0 4.8A2.4 2.4 0 0 0 6 16m2-1c8 0 10-2 10-7m0 0a2.4 2.4 0 1 0 0-4.8A2.4 2.4 0 0 0 18 8'],
  [/curl|shell|terminal|cmd\.exe|ssh|zsh|bash|iterm/i,'#445065','m5 6 6 6-6 6m7 0h7'],
  [/chat|telegram|slack|微信|claude|discord/i,'#148865','M4 10a7 7 0 0 1 7-6h3a7 7 0 1 1 0 14h-4l-5 3 1-5a7 7 0 0 1-2-6ZM9 10h6m-6 3h3'],
  [/cloud|sync|dropbox|cloudd|onedrive/i,'#22799d','M7 18a4 4 0 0 1-1-8 6 6 0 0 1 12-1 4.5 4.5 0 0 1 0 9H7Z'],
  [/music|spotify|player|vlc|video|音乐/i,'#c6496d','M10 17a3 3 0 1 1-3-3h3V6l9-2v11a3 3 0 1 1-3-3h3'],
  [/code|codex|node|python|studio|docker|cargo|xcode/i,'#266bbd','m8 7-5 5 5 5m8-10 5 5-5 5M14 4l-4 16'],
  [/network|mDNS|proxy|service|daemon|系统/i,'#567387','M4 8q8-7 16 0M7 12q5-5 10 0m-7 4q2-2 4 0m-2 3h.1'],
  [/^$/,'#747f92','M8 9a4 4 0 1 1 6 3.5c-2 1-2 1.5-2 3M12 19h.1']
];
const appShapes=[
  ['#5069b3','M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z'],
  ['#a85b3d','M12 3 4 8v9l8 4 8-4V8ZM4 8l8 5 8-5m-8 5v8'],
  ['#42678a','M4 6h16v12H4zM4 10h16m-12 0v8'],
  ['#8161ae','m12 3 9 5-9 5-9-5ZM3 12l9 5 9-5M3 16l9 5 9-5']
];
function badge(r,icons=liveData?.icons){
  const png=icons?.[r.app];
  if(typeof png==='string' && /^iVBOR[A-Za-z0-9+/]+=*$/.test(png))
    return '<img class="app-badge" alt="" src="data:image/png;base64,'+png+'">';
  const name=String(r.app||'');
  const found=appGlyphs.find(([match])=>match.test(name));
  const [color,path]=found?found.slice(1):appShapes[Array.from(name).reduce((n,c)=>(n*31+c.codePointAt(0))>>>0,0)%appShapes.length];
  return `<svg class="app-badge fallback" viewBox="0 0 24 24" aria-hidden="true" fill="none"><rect width="24" height="24" rx="6" fill="${color}"/><path d="${path}" fill="none" stroke="white" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.65" transform="translate(1.8 1.8) scale(.85)"/></svg>`;
}
function requestRows(data,filter){
  const rows=[];
  if(filter==='all'||filter==='active')for(const r of data.connections||[])rows.push({...r,status:'active'});
  if(filter==='all'||filter==='ended')for(const r of data.ended||[])rows.push({...r,status:'ended'});
  if(filter==='all'||filter==='failed')for(const f of data.failures||[]){
    // 失败日志中的 port 是入口。目标带端口时按结尾拆分，支持带方括号的 IPv6；
    // 没有足够依据时宁可只展示原文，也不能用错误的端口生成规则。
    const match=/^(?:\[([0-9a-f.:]+)\]|([^:]+)):(\d+)$/i.exec(f.target);
    const addr=match?.[1]||match?.[2]||'',isIp=addr.includes(':')||/^\d+(\.\d+){3}$/.test(addr);
    rows.push({...f,status:'failed',route:[],ip:isIp?addr:'',host:!isIp?addr:'',port:match?.[3],
      inbound:f.port,entry:f.port?monitorText('固定端口')+' :'+f.port:monitorText(liveScope==='ports'?'多端口代理':'系统代理 / TUN')});
  }
  return rows;
}
function makeFilter(input){
  const tokens=asText(input).match(/(?:[^\s"]|"(?:\\.|[^"\\])*"?)+/g)||[];
  const checks=tokens.map(token=>{
    const match=/^(-?)(?:(app|process|host|ip|port|in|node|route|rule|error):)?(.*)$/.exec(token);
    const [,exclude,field,quoted]=match;
    const term=quoted.replace(/^"|"$/g,'').replace(/\\(["\\])/g,'$1');
    return row=>{
      if(!term)return true;
      const found=field==='port'||field==='in'?
        asText(field==='port'?row.port:row.inbound)===term:asText(
          field==='node'?row.route[0]:field==='route'?row.route.join(' '):field==='rule'?ruleLabel(row):
          field==='error'?monitorText(row.cause||''):field?row[field]:
          [row.app,row.process,row.entry,row.host,row.ip,row.target,row.port,row.rule,row.payload,row.cause,...row.route].join(' ')
        ).includes(term);
      return exclude?!found:found;
    };
  });
  return row=>checks.every(test=>test(row));
}
function liveNote(){
  const label=paused?'已暂停刷新':hovering?'悬停中，移开后继续刷新':liveRows.contains(document.activeElement)?'键盘选择中，移开焦点后继续刷新':'每 1.5 秒刷新';
  $('liveStatus').textContent=liveData?.error||[liveRows.dataset.count,monitorText(label),monitorText('点击连接查看详情')].filter(Boolean).join('  ·  ');
}
function drawLive(){
  const d=liveData||{}, state=requestState(), rows=requestRows(d,state);
  const protocol=$('protocolFilter').value, order=$('liveOrder').value;
  const liveCount=d.connections?.length||0;
  $('closeAll').disabled=!liveCount||state==='failed'||state==='ended';
  $('pauseLive').textContent=monitorText(paused?'恢复刷新':'暂停刷新');
  $('pauseLive').setAttribute('aria-pressed',String(paused));
  $('archiveToggle').textContent=monitorText(d.archivePaused?'恢复记录':'暂停记录');
  $('archiveClear').disabled=!d.ended?.length&&!d.failures?.length;
  $('archiveNotice').textContent=[
    d.archivePaused?'已暂停此入口的短时记录。活动连接仍可查看。':d.archiveLimited?'连接较多，部分连接未纳入短时记录。':'',
    state!=='active'?'最近 15 分钟，仅存于内存。极短连接可能漏采，失败仅包含已收到的拨号错误。':'',
  ].filter(Boolean).map(monitorText).join(' ');
  const rate=n=>Number.isFinite(n)?bytes(n)+'/s':'—';
  const transfer=Number.isFinite(d.upload)&&Number.isFinite(d.download)?bytes(d.download+d.upload):'—';
  $('liveStats').innerHTML=[['当前连接',liveCount],['下载',rate(d.down)],['上传',rate(d.up)],['本次传输',transfer],['内核内存',Number.isFinite(d.memory)?bytes(d.memory):'—']].map(([key,v])=>'<div><small>'+monitorText(key)+'</small><b>'+v+'</b></div>').join('');
  const match=makeFilter($('connectionFilter').value);
  const shown=rows.filter(r=>(!protocol||protocol===r.network?.toUpperCase())&&match(r));
  const numeric=r=>order==='start'?observedTime(r):order==='duration'?durationMs(r):r[order];
  const score=r=>Number.isFinite(numeric(r))?numeric(r):-1;
  shown.sort((a,b)=>score(b)-score(a));
  liveRows.dataset.count=shown.length+' / '+rows.length;
  liveNote();
  $('showFailures').hidden=!d.failures?.length||state==='failed';
  $('showFailures').textContent=monitorText('近期失败')+' '+(d.failures?.length||0)+' ›';
  $('moreLive').hidden=shown.length<=liveLimit;
  // 行只绑定内核的稳定 ID。已结束或失败的行不能断开，失败记录不会虚构流量与出口。
  const esc=escapeHtml;
  liveRows.innerHTML=shown.slice(0,liveLimit).map(r=>{
    const failed=r.status==='failed',active=r.status==='active';
    const title=failed?monitorText(r.cause):r.route[0]||monitorText(active?'等待选路':'未提供');
    const sub=failed?shortTime(r.at):elapsed(r);
    // 结束记录的说明独占一行，不能把上传量推到省略号后。失败日志仍只显示空值。
    const sizes=failed?'—':'↓ '+byteReading(r.download);
    const extra=failed?'':'<small>↑ '+byteReading(r.upload)+'</small>'+
      (r.endedBy?'<small>'+monitorText('末次采样')+'</small>':'');
    const status=active?'<button class="button button-small" data-cut="'+esc(r.id)+'">'+monitorText('断开')+'</button>':'<span class="journal-state">'+stateText(r.status)+'</span>';
    return '<div class="connection" data-status="'+r.status+'"><button class="live-row" data-detail="'+esc(r.id)+'">'+
      badge(r)+'<span><b'+(r.app?' translate="no"':'')+'>'+esc(appLabel(r))+'</b>'+(r.process&&r.process!==r.app?'<small title="'+esc(r.process)+'">'+esc(r.process)+'</small>':'')+'<small>'+esc(r.entry)+'</small></span>'+
      '<span><b translate="no">'+esc(targetLabel(r))+'</b><small>'+esc([r.network?.toUpperCase(),failed?null:ruleLabel(r)].filter(Boolean).join(' · '))+'</small></span>'+
      '<span><b'+(!failed&&r.route[0]?' translate="no"':'')+' title="'+esc(title)+'">'+esc(title)+'</b><small>'+esc(sub)+'</small></span>'+
      '<span class="live-bytes"><b>'+sizes+'</b>'+extra+'</span></button>'+status+'</div>';
  }).join('')||'<div class="empty-state">'+monitorText(d.error?'暂时无法读取连接':!liveData?'正在读取…':
    state!=='active'?'暂无匹配记录':d.active?'没有匹配的活动连接':liveScope==='system'?'请先开启系统代理或 TUN':'请先启动多端口代理')+'</div>';
}
monitorSegments('requestState','state',()=>{liveLimit=100;drawLive()});
$('filterHelp').onclick=()=>{
  const form=$('buildFilter');
  form.hidden=!form.hidden;
  $('filterHelp').setAttribute('aria-expanded',String(!form.hidden));
  if(!form.hidden)$('filterValue').focus();
};
$('buildFilter').onsubmit=event=>{
  event.preventDefault();
  const input=$('connectionFilter'),text=$('filterValue').value.trim();
  if(!text)return;
  const next=(input.value.trim()+' '+$('filterMode').value+$('filterField').value+':'+JSON.stringify(text)).trim();
  if(next.length>input.maxLength)return notify(monitorText('筛选条件过长，请删减后重试'));
  input.value=next;$('filterValue').value='';input.oninput();
};
$('clearFilters').onclick=()=>{
  $('filterValue').value=$('connectionFilter').value=$('protocolFilter').value='';
  $('connectionFilter').oninput();
};
async function archiveAction(action){
  const scope=liveScope;
  if(action!=='archive-resume'&&!confirm(monitorText('清空当前入口的结束和失败记录？不会断开活动连接，也不会清除运行日志。')))return;
  $('archiveToggle').disabled=$('archiveClear').disabled=true;
  try{
    await monitor(scope,action);
    if(scope!==liveScope)return;
    liveRevision++;
    liveData={...liveData,ended:[],failures:[],archivePaused:action==='archive-pause'||(action==='archive-clear'&&liveData?.archivePaused)};
  }catch(error){notify(error.message)}
  finally{$('archiveToggle').disabled=false;drawLive();pollConnections()}
}
$('archiveToggle').onclick=()=>archiveAction(liveData?.archivePaused?'archive-resume':'archive-pause');
$('archiveClear').onclick=()=>archiveAction('archive-clear');
function frozen(){
  // 从健康看板直接跳转时，指针可能正好落到空列表。没有可点击行时应先拿到首个快照。
  return paused||(hovering&&!!liveRows.querySelector('.live-row'))||detailDialog.open||liveRows.contains(document.activeElement);
}
async function pollConnections(){
  if(frozen()||liveBusy||!onPage('connections'))return;
  liveBusy=true;
  const revision=liveRevision;
  try{
    const d=await monitor(liveScope,'list');
    if(revision!==liveRevision||frozen()||!onPage('connections'))return;
    d.when=Date.now();
    if(d.active&&liveData?.active){
      const dt=Math.max(.01,(d.when-liveData.when)/1000);
      d.down=Math.max(0,d.download-liveData.download)/dt;
      d.up=Math.max(0,d.upload-liveData.upload)/dt;
    }
    liveData=d;drawLive();
  }catch(e){
    if(revision===liveRevision&&!frozen()){liveData={error:e.message};drawLive();}
  }finally{
    liveBusy=false;
    if(revision!==liveRevision)pollConnections();
  }
}
monitorSegments('connectionScopes','scopeId',scope=>{
  liveScope=scope;liveRevision++;liveLimit=100;liveData=null;paused=false;hovering=false;drawLive();pollConnections();
});
for(const id of ['connectionFilter','protocolFilter','liveOrder'])$(id).oninput=()=>{liveLimit=100;drawLive()};
$('moreLive').onclick=()=>{liveLimit+=100;drawLive()};
$('pauseLive').onclick=()=>{paused=!paused;liveRevision++;drawLive();pollConnections()};
liveRows.onfocusin=liveNote;
liveRows.onfocusout=()=>queueMicrotask(liveNote);
liveRows.onmouseenter=()=>{hovering=true;liveNote()};
liveRows.onmouseleave=()=>{hovering=false;liveNote();pollConnections()};
async function disconnect(id){
  const scope=liveScope;
  // 请求返回时用户可能已经切换入口又切回来。仅移除发起操作时看到的连接，
  // 避免旧的“全部断开”响应抹掉新快照，或关闭用户刚打开的另一条连接的详情。
  const selected=new Set(id?[id]:(liveData?.connections||[]).map(row=>row.id));
  try{
    await monitor(scope,id?'close':'clear',id);
    if(scope!==liveScope)return;
    liveRevision++;
    if(detailDialog.open&&selected.has(detail?.id))detailDialog.close();
    if(liveData)liveData.connections=(liveData.connections||[]).filter(r=>!selected.has(r.id));
    drawLive();pollConnections();
  }catch(e){
    if(scope===liveScope&&detailDialog.open&&selected.has(detail?.id))$('copyNote').textContent=e.message;
    else notify(e.message);
  }
}
$('closeAll').onclick=()=>{if(confirm('断开当前入口的全部连接？这也包括被搜索条件隐藏的连接。'))disconnect()};
// 选中具体连接后才读取本机已有的 DNS 日志。绝不为了“补齐”时间线重发查询。
// 同域、同时间窗也可能来自另一个进程，所以始终标明候选，不能作为确定的一次请求耗时。
async function relatedDns(r){
  const box=$('relatedDns');
  if(!box)return;
  if(!appState.settings.network?.dnsLog){
    box.textContent=monitorText('DNS 查询记录未开启，不会为此连接额外查询。');
    return;
  }
  const normalize=s=>asText(s).replace(/\.$/,'');
  const reference=r.at||Date.parse(r.start);
  // 老内核或部分接入方式可能没有开始时间。首次采样可能远晚于建连，不能拿来补时间窗。
  if(!Number.isFinite(reference)||reference<=0){
    box.textContent=monitorText('没有匹配的 DNS 记录。');
    return;
  }
  try{
    const data=await monitor('system','dns');
    if(!box.isConnected)return;
    const matches=(data.rows||[]).filter(d=>normalize(d.host)===normalize(r.host)&&Math.abs(d.at-reference)<=30000&&
      (!r.ip||(d.addresses||[]).includes(r.ip))).sort((a,b)=>Math.abs(a.at-reference)-Math.abs(b.at-reference)).slice(0,4);
    if(!matches.length){
      box.textContent=monitorText('没有匹配的 DNS 记录。');
      return;
    }
    box.innerHTML='<p>'+monitorText('可能相关。按同域名、前后 30 秒和已知目标 IP 匹配，无法确认来自同一进程。')+'</p>'+
      matches.map(d=>'<b>'+escapeHtml([shortTime(d.at),d.kind,d.cached?monitorText('缓存'):d.server,Number.isFinite(d.ms)?d.ms+' ms':''].filter(Boolean).join(' · '))+
        '</b><p>'+escapeHtml(d.addresses?.join(' · ')||monitorText('无地址'))+'</p>').join('');
  }catch{if(box.isConnected)box.textContent=monitorText('暂时无法读取 DNS 记录')}
}
function ruleChoices(r){
  const candidates=[];
  const host=r.host?.replace(/\.$/,'');
  if(host&&/^[a-zA-Z0-9.-]{1,253}$/.test(host)&&!/^[0-9.]+$/.test(host))candidates.push(['domain',host,'为域名建规则']);
  if(r.ip&&/^[\da-f.:]+$/i.test(r.ip))candidates.push(['cidr',r.ip+(r.ip.includes(':')?'/128':'/32'),'为 IP 建规则']);
  if(!r.inferred&&r.process)candidates.push(['process',r.process,'为进程建规则']);
  return candidates;
}
function createDraft(kind){
  const choice=ruleChoices(detail).find(([key])=>key===kind);
  if(!choice)return;
  if(savingRules)return;
  switchRuleScope(false);
  const [,value]=choice;
  let index=ruleDraft.findIndex(rule=>rule.kind===kind&&rule.value===value);
  if(index<0){
    if(ruleDraft.length>=128){$('copyNote').textContent=monitorText('最多添加 128 条规则');return;}
    // 保留未保存的草稿，新增项排在最前。只有用户检查目标策略并点击保存后才会实际生效。
    ruleDraft.unshift({kind,value,action:'proxy'});index=0;markDirty();renderRules();
  }
  detailDialog.close();navigate('routing');
  // 已保存的同一条件可能在折叠区。按全局优先级找回它，避免再次插入或误选新草稿。
  if(savedRows.has(ruleDraft[index])) $('savedRuleList').open=true;
  const input=$('rulesForm').querySelector(`[data-index="${index}"] input`);
  input?.focus();input?.select();
  notify(monitorText('请确认匹配内容和动作。保存后仅用于系统代理与 TUN 的规则模式。'));
}
function disconnectGroups(r){
  // 展示名称并不唯一，节点必须按后端给出的实际出口 ID 判断；推断的应用不具备批量断开依据。
  const filters=[];
  if(r.app&&!r.inferred)filters.push(['app','相同应用',r.app,c=>c.app===r.app&&!c.inferred]);
  if(liveScope==='ports'&&r.inbound)filters.push(['in','相同固定端口',':'+r.inbound,c=>c.inbound===r.inbound]);
  if(r.exitId)filters.push(['node','相同出口节点',r.route[0],c=>c.exitId===r.exitId]);
  return filters.map(([key,label,name,test])=>({key,label,name,ids:(liveData.connections||[]).filter(test).map(c=>c.id)})).filter(g=>g.ids.length);
}
async function disconnectGroup(key){
  const group=disconnectGroups(detail).find(g=>g.key===key);
  if(!group)return;
  const {ids,label,name}=group,scope=liveScope;
  if(!confirm(monitorText(label)+' · '+name+' × '+ids.length+'\n'+monitorText('断开当前入口中这批活动连接？包含被筛选隐藏的连接，不影响之后新建的连接。')))return;
  const closed=new Set();
  const current=detail;
  $('detailBody').querySelectorAll('button').forEach(b=>b.disabled=true);
  let error='';
  try{
    // 按确认时的 UUID 分批发送。少数连接可能自己结束，其他批次仍须处理。
    // 整批失败通常意味着控制通道不可用，此时停止，不回退为“断开全部”。
    for(let i=0;i<ids.length;i+=512){
      const result=await postData('/monitor',{scope,action:'close-selected',ids:ids.slice(i,i+512)});
      for(const id of result.closed||[])closed.add(id);
      if(result.failed&&!result.closed?.length)break;
    }
  }catch(e){error=e.message}
  if(liveScope===scope&&liveData?.connections){
    liveRevision++;
    liveData.connections=liveData.connections.filter(c=>!closed.has(c.id));
    drawLive();
  }
  if(detail===current&&detailDialog.open)detailDialog.close();
  notify([monitorText('已断开')+' '+closed.size+' / '+ids.length,error].filter(Boolean).join(' · '));
  pollConnections();
}
function openDetail(r){
  detail=r;
  const t=monitorText,esc=escapeHtml;
  $('copyNote').textContent='';
  $('detailsTitle').textContent=t(r?'连接详情':'近期失败');
  if(r){
    const failed=r.status==='failed', active=r.status==='active';
    const observations=[['开始时间',Date.parse(r.start)],['首次采样',r.firstSeen],['末次采样',r.lastSeen],['确认已结束',r.endedBy],['收到失败日志',r.at]]
      .filter(([,at])=>Number.isFinite(at)&&at>0).map(([name,at])=>[t(name),fullTime(at)]);
    const items=[['状态',stateText(r.status)],['应用',appLabel(r)],['进程',r.process||t('未识别')],['入口',t(r.entry)],['域名',r.host,'host'],['目标 IP',r.ip,'ip'],['目标端口',r.port],['传输协议',r.network?.toUpperCase()]];
    if(failed)items.push(['失败原因',t(r.cause)]);
    else items.push(['命中规则',ruleLabel(r)],['出口节点',r.route[0]],['完整线路',routeLabel(r)],['连接时长',elapsed(r)],['下载 / 上传',bytes(r.download)+' / '+bytes(r.upload)]);
    const fields=items.map(([name,value,key])=>[t(name),value,key]);
    const summary=[...fields,...observations].map(([name,value])=>name+'　'+(value||'—')).join('\n');
    const groups=active?disconnectGroups(r):[],candidates=ruleChoices(r);
    const note=failed?'失败日志没有连接编号，无法判断应用或精确建连时间。':active?'时间来自内核或本机采样，未采集握手耗时。':'结束发生在末次采样和确认结束之间。时长及流量只统计至末次采样。';
    $('detailBody').innerHTML='<div class="detail-app">'+badge(r)+'<strong>'+esc(targetLabel(r))+'</strong></div>'+
      '<h3>'+t('请求时间线')+'</h3><ol class="timeline">'+observations.map(([name,at])=>'<li>'+name+'<time>'+at+'</time></li>').join('')+'</ol><p>'+t(note)+'</p>'+
      (r.host&&liveScope==='system'?'<h3>'+t('关联 DNS')+'</h3><div id="relatedDns" class="related-dns"><p>'+t('正在读取…')+'</p></div>':'')+
      '<dl>'+fields.map(([name,value,key])=>'<dt>'+name+'</dt><dd translate="no">'+esc(value||'—')+(value&&key?'<button class="link-button" data-field="'+key+'">'+t('复制')+'</button>':'')+'</dd>').join('')+'</dl>'+
      (candidates.length?'<div class="detail-actions">'+candidates.map(([kind,,label])=>'<button class="button button-small" data-draft="'+kind+'">'+t(label)+'</button>').join('')+'</div>':'')+
      (groups.length?'<h3>'+t('批量断开')+'</h3><div class="detail-actions">'+groups.map(group=>'<button class="button button-small danger" data-disconnect="'+group.key+'">'+t(group.label)+' · '+group.ids.length+'</button>').join('')+'</div>':'')+
      '<div class="button-row"><button class="button button-primary" data-field="summary">'+t('复制连接摘要')+'</button>'+(active?'<button class="button danger" id="detailCut">'+t('断开连接')+'</button>':'')+'</div>';
    if(active)$('detailCut').onclick=()=>disconnect(r.id);
    detail={...r,summary};
    relatedDns(r);
  }else{
    $('detailBody').innerHTML='<p>'+t('当前入口最近的拨号错误，来自运行日志。未建立的连接没有活动连接编号。')+'</p>'+
      liveData.failures.map(f=>'<div class="failure-row"><b>'+esc(f.target)+'</b><small>'+esc([f.time,f.port?t('端口')+' '+f.port:'',f.network,t(f.cause)].filter(Boolean).join(' · '))+'</small></div>').join('');
  }
  detailDialog.showModal();detailDialog.scrollTop=0;
}
$('detailBody').onclick=async e=>{
  if(!detail)return;
  const {draft,disconnect:group,field}=e.target.dataset;
  if(draft)return createDraft(draft);
  if(group)return disconnectGroup(group);
  if(!field)return;
  try{await navigator.clipboard.writeText(detail[field]);$('copyNote').textContent=monitorText('已复制到剪贴板');}
  catch{$('copyNote').textContent=monitorText('无法写入剪贴板，请选中文字复制');}
};
$('dismissDetail').onclick=()=>detailDialog.close();
// 浏览器会把对话框的焦点还给触发行。鼠标用户移开后应自动恢复，键盘用户保留原行焦点。
detailDialog.onclose=()=>{
  if(liveRows.contains(document.activeElement)&&!document.activeElement.matches(':focus-visible'))document.activeElement.blur();
  detail=null;$('detailBody').replaceChildren();pollConnections()};
$('showFailures').onclick=()=>openDetail(null);
liveRows.onclick=e=>{
  const cut=e.target.closest('[data-cut]');
  if(cut)return disconnect(cut.dataset.cut);
  const id=e.target.closest('[data-detail]')?.dataset.detail;
  if(!id||!liveData)return;
  const row=requestRows(liveData,requestState()).find(r=>r.id===id);if(row)openDetail(row);
};
setInterval(pollConnections,1500);
// 纯展示切换复用本次快照，暂停状态下也能立即刷新，不重新查询连接或历史接口。
document.addEventListener('portshunt:language',()=>{
  if(liveData&&!detailDialog.open)drawLive();
  renderHistory();
});

// 历史只在页面可见时查询。固定端口排行只读取多端口内核，避免把系统出口混入分母。
let historic=null, historyRevision=0, historySaving=false;
function renderHistory(){
  if(!historic)return;
  const {totals:t,days,paused,error}=historic;
  const total=t.upload+t.download, rank=selectedValue('rankBy','rank');
  const dateLabel=d=>d.date.slice(5).replace('-','/');
  $('historyRange').textContent=days.length>1?dateLabel(days[0])+' – '+dateLabel(days.at(-1)):days[0].date;
  $('historyTotals').innerHTML=[['合计流量',total],['下载',t.download],['上传',t.upload]].map(([name,value])=>'<div><small>'+name+'</small><strong>'+bytes(value)+'</strong></div>').join('');
  const bars=$('dailyBars'), max=Math.max(1,...days.map(d=>d.upload+d.download));
  if(days.length===1){
    bars.className='daily-single';
    bars.innerHTML='<i style="width:'+100*t.download/max+'%"></i><i style="width:'+100*t.upload/max+'%"></i>';
  }else{
    bars.className='daily-series';
    bars.innerHTML=days.map((d,i)=>{
      const tip=d.date+'　下载 '+bytes(d.download)+'　上传 '+bytes(d.upload);
      return '<div role="img" tabindex="0" aria-label="'+tip+'" title="'+tip+'"><span><i style="height:'+100*d.download/max+'%"></i><i style="height:'+100*d.upload/max+'%"></i></span><small>'+((days.length<=10||i%5===0||i===days.length-1)?d.date.slice(-2):'')+'</small></div>';
    }).join('');
  }
  // 开启本次运行的域名统计之前只持有总流量，不能把这一部分算作“未识别”。
  const isDomain=rank==='domains',denominator=isDomain?t.trackedBytes||0:total;
  $('domainTools').hidden=!isDomain;
  $('toggleDomains').textContent=monitorText(historic.trackDomains?'关闭并清空':'本次运行开启');
  const entries=Object.entries(t[rank]||{});
  const unknown=denominator-entries.reduce((sum,[,n])=>sum+n,0);
  if(unknown>0)entries.push(['未识别',unknown]);
  entries.sort((a,b)=>b[1]-a[1]);
  $('rankHint').textContent=monitorText(isDomain?'本次运行 · 开启后统计':rank==='ports'?'仅统计多端口代理':'按上传与下载合计排序');
  const html=entries.map(([label,value],index)=>{
    const share=100*value/Math.max(denominator,1);
    const icon=rank==='apps'?badge({app:Object.hasOwn(t.apps||{},label)?label:''},historic.icons||{}):'';
    return '<div class="history-row"><small>'+(index+1)+'</small><b'+(Object.hasOwn(t[rank]||{},label)?' translate="no"':'')+'>'+icon+escapeHtml(label)+'</b><span><i style="width:'+share+'%"></i></span><small>'+share.toFixed(1)+'%</small><strong>'+byteReading(value)+'</strong></div>';
  }).join('')||'<div class="empty-state">'+monitorText(isDomain&&!historic.trackDomains?'域名统计默认关闭':'这个时段暂无流量')+'</div>';
  if($('historyRows').innerHTML!==html)$('historyRows').innerHTML=html;
  $('historyNote').textContent=error||monitorText(paused?'历史记录已暂停。实时统计仍在运行。':'本机仅保存近 31 天的流量汇总，域名不写入磁盘。极短连接可能无法识别。');
  $('pauseHistory').textContent=paused?'继续记录':'暂停记录';
}
async function loadHistory(action='list'){
  if(historySaving||!onPage('history'))return;
  const revision=++historyRevision;
  historySaving=action!=='list';
  const scope=$('historyScope').value,period=selectedValue('periods','period');
  if(historySaving)for(const id of ['clearHistory','pauseHistory','toggleDomains'])$(id).disabled=true;
  try{
    const result=await postData('/history',{action,scope,period});
    if(revision!==historyRevision)return;
    historic=result;renderHistory();
  }catch(e){if(revision===historyRevision)$('historyNote').textContent=e.message;}
  finally{
    if(revision===historyRevision){
      historySaving=false;
      for(const id of ['clearHistory','pauseHistory','toggleDomains'])$(id).disabled=false;
      if(scope!==$('historyScope').value||period!==selectedValue('periods','period'))loadHistory();
    }
  }
}
monitorSegments('periods','period',()=>loadHistory());
let previousScope='all';
monitorSegments('rankBy','rank',rank=>{
  const scope=$('historyScope');
  if(rank==='ports'){
    if(!scope.disabled)previousScope=scope.value;
    scope.value='ports';scope.disabled=true;
  }else if(scope.disabled){scope.disabled=false;scope.value=previousScope;}
  loadHistory();
});
$('historyScope').onchange=()=>loadHistory();
$('pauseHistory').onclick=()=>loadHistory(historic?.paused?'resume':'pause');
$('toggleDomains').onclick=()=>{
  const enabled=historic?.trackDomains;
  if(enabled&&!confirm(monitorText('关闭域名统计并清空所有入口的内存记录？')))return;
  loadHistory(enabled?'domains-off':'domains-on');
};
$('clearHistory').onclick=()=>{if(confirm('清空本机所有日期、所有入口的流量历史？此操作无法撤销，不会重置仪表盘本次用量。'))loadHistory('clear')};
setInterval(()=>loadHistory(),15000);
