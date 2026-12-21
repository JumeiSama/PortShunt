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
function elapsed(row){
  const age=(liveData?.when-Date.parse(row.start))/1000;
  if(!Number.isFinite(age))return '—';
  const sec=Math.max(0,Math.floor(age)), min=Math.floor(sec/60);
  return min>=60?Math.floor(min/60)+' 时 '+min%60+' 分':min?min+' 分 '+sec%60+' 秒':sec+' 秒';
}
function targetLabel(r){
  const name=r.host||r.ip||'未知目标';
  return (name.includes(':')?'['+name+']':name)+(r.port?':'+r.port:'');
}
const ruleLabel=r=>[r.rule,r.payload].filter(Boolean).join(' · ')||'未提供';
const appLabel=r=>(r.app||'未识别')+(r.inferred?'（推断）':'');
const routeLabel=r=>r.route.slice().reverse().join(' → ')||'等待选路';
function badge(r){
  const png=liveData?.icons?.[r.app];
  // 只展示后端提供的内嵌 PNG，未知来源用首字标识。不能通过图标向访问目标额外发请求。
  return typeof png==='string' && /^[A-Za-z0-9+/]+=*$/.test(png)?
    '<img class="app-badge" alt="" src="data:image/png;base64,'+png+'">':
    '<span class="app-badge" aria-hidden="true">'+escapeHtml(Array.from(r.app||'?')[0])+'</span>';
}
function liveNote(){
  const label=paused?'已暂停刷新':hovering?'悬停中，移开后继续刷新':liveRows.contains(document.activeElement)?'键盘选择中，移开焦点后继续刷新':'每 1.5 秒刷新';
  $('liveStatus').textContent=liveData?.error||[liveRows.dataset.count,label,'点击连接查看详情'].filter(Boolean).join('  ·  ');
}
function drawLive(){
  const d=liveData||{}, rows=d.connections||[], query=$('connectionFilter').value.trim().toLowerCase();
  const protocol=$('protocolFilter').value, order=$('liveOrder').value;
  $('closeAll').disabled=!rows.length;
  $('pauseLive').textContent=paused?'恢复刷新':'暂停刷新';
  $('pauseLive').setAttribute('aria-pressed',String(paused));
  $('liveStats').innerHTML=[['当前连接',rows.length],['下载',bytes(d.down||0)+'/s'],['上传',bytes(d.up||0)+'/s'],['本次传输',bytes((d.download||0)+(d.upload||0))],['内核内存',bytes(d.memory||0)]].map(([key,v])=>'<div><small>'+key+'</small><b>'+v+'</b></div>').join('');
  const shown=rows.filter(r=>(!protocol||protocol===r.network?.toUpperCase())&&[r.app,r.process,r.entry,r.host,r.ip,r.port,r.rule,r.payload,...r.route].join(' ').toLowerCase().includes(query));
  shown.sort((a,b)=>order==='start'?Date.parse(b.start)-Date.parse(a.start):order==='duration'?Date.parse(a.start)-Date.parse(b.start):b[order]-a[order]);
  liveRows.dataset.count=shown.length+' / '+rows.length+' 条';
  liveNote();
  $('showFailures').hidden=!d.failures?.length;
  $('showFailures').textContent='近期失败 '+(d.failures?.length||0)+' ›';
  $('moreLive').hidden=shown.length<=liveLimit;
  // 记录绑定的是稳定连接 ID，列表排序变化后不会断开同一行号上的新连接。
  liveRows.innerHTML=shown.slice(0,liveLimit).map(r=>{
    const esc=escapeHtml;
    return '<div class="connection"><button class="live-row" data-detail="'+esc(r.id)+'">'+
      badge(r)+'<span><b>'+esc(appLabel(r))+'</b>'+(r.process&&r.process!==r.app?'<small title="'+esc(r.process)+'">'+esc(r.process)+'</small>':'')+'<small>' +esc(r.entry)+'</small></span>'+
      '<span><b>'+esc(targetLabel(r))+'</b><small>'+esc([r.network?.toUpperCase(),ruleLabel(r)].join(' · '))+'</small></span>'+
      '<span><b>'+esc(r.route[0]||'等待选路')+'</b><small>'+elapsed(r)+'</small></span>'+
      '<span class="live-bytes"><b>↓ '+bytes(r.download)+'</b><small>↑ '+bytes(r.upload)+'</small></span></button>'+
      '<button class="button button-small" data-cut="'+esc(r.id)+'">断开</button></div>';
  }).join('')||'<div class="empty-state">'+(d.error?'暂时无法读取连接':!liveData?'正在读取…':d.active?'没有匹配的活动连接':liveScope==='system'?'请先开启系统代理或 TUN':'请先启动多端口代理')+'</div>';
}
function frozen(){
  return paused||hovering||detailDialog.open||liveRows.contains(document.activeElement);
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
  try{
    await monitor(scope,id?'close':'clear',id);
    if(scope!==liveScope)return;
    liveRevision++;
    if(detailDialog.open)detailDialog.close();
    if(liveData)liveData.connections=(liveData.connections||[]).filter(r=>id&&r.id!==id);
    drawLive();pollConnections();
  }catch(e){if(detailDialog.open)$('copyNote').textContent=e.message;else notify(e.message);}
}
$('closeAll').onclick=()=>{if(confirm('断开当前入口的全部连接？这也包括被搜索条件隐藏的连接。'))disconnect()};
function openDetail(r){
  detail=r;
  $('copyNote').textContent='';
  $('detailsTitle').textContent=r?'连接详情':'近期失败';
  if(r){
    const start=Date.parse(r.start);
    const items=[['应用',appLabel(r)],['进程',r.process||'未识别'],['入口',r.entry],['域名',r.host,'host'],['目标 IP',r.ip,'ip'],['目标端口',r.port],['传输协议',r.network?.toUpperCase()],['命中规则',ruleLabel(r)],['出口节点',r.route[0]],['完整线路',routeLabel(r)],['开始时间',Number.isFinite(start)?new Date(start).toLocaleString():''],['连接时长',elapsed(r)],['下载 / 上传',bytes(r.download)+' / '+bytes(r.upload)]];
    const summary=items.map(([name,value])=>name+'　'+(value||'—')).join('\n');
    $('detailBody').innerHTML='<div class="detail-app">'+badge(r)+'<strong>'+escapeHtml(targetLabel(r))+'</strong></div><dl>'+
      items.map(([name,value,key])=>'<dt>'+name+'</dt><dd>'+escapeHtml(value||'—')+(value&&key?'<button class="link-button" data-field="'+key+'">复制</button>':'')+'</dd>').join('')+
      '</dl><div class="button-row"><button class="button button-primary" data-field="summary">复制连接摘要</button><button class="button danger" id="detailCut">断开连接</button></div>';
    $('detailCut').onclick=()=>disconnect(r.id);
    detail={...r,summary};
  }else{
    $('detailBody').innerHTML='<p>当前入口最近的拨号错误，来自运行日志。未建立的连接没有活动连接编号。</p>'+
      liveData.failures.map(f=>'<div class="failure-row"><b>'+escapeHtml(f.target)+'</b><small>'+escapeHtml([f.time,f.port?'端口 '+f.port:'',f.network,f.cause].filter(Boolean).join(' · '))+'</small></div>').join('');
  }
  detailDialog.showModal();detailDialog.scrollTop=0;
}
$('detailBody').onclick=async e=>{
  const key=e.target.dataset.field;if(!key||!detail)return;
  try{await navigator.clipboard.writeText(detail[key]);$('copyNote').textContent='已复制到剪贴板';}
  catch{$('copyNote').textContent='无法写入剪贴板，请选中文字复制';}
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
  const row=liveData?.connections?.find(r=>r.id===id);if(row)openDetail(row);
};
setInterval(pollConnections,1500);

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
  const entries=Object.entries(t[rank]);
  const unknown=total-entries.reduce((sum,[,n])=>sum+n,0);
  if(unknown>0)entries.push(['未识别',unknown]);
  entries.sort((a,b)=>b[1]-a[1]);
  $('rankHint').textContent=rank==='ports'?'仅统计多端口代理':'按上传与下载合计排序';
  const html=entries.map(([label,value],index)=>{
    const share=100*value/Math.max(total,1);
    return '<div class="history-row"><small>'+(index+1)+'</small><b>'+escapeHtml(label)+'</b><span><i style="width:'+share+'%"></i></span><small>'+share.toFixed(1)+'%</small><strong>'+bytes(value)+'</strong></div>';
  }).join('')||'<div class="empty-state">这个时段暂无流量</div>';
  if($('historyRows').innerHTML!==html)$('historyRows').innerHTML=html;
  $('historyNote').textContent=error||(paused?'历史记录已暂停。实时统计仍在运行。':'仅在本机保留最近 31 天的汇总，不记录访问目标。未识别包含采样间隔内结束的短连接。');
  $('pauseHistory').textContent=paused?'继续记录':'暂停记录';
}
async function loadHistory(action='list'){
  if(historySaving||!onPage('history'))return;
  const revision=++historyRevision;
  historySaving=action!=='list';
  const scope=$('historyScope').value,period=selectedValue('periods','period');
  if(historySaving)for(const id of ['clearHistory','pauseHistory'])$(id).disabled=true;
  try{
    const result=await postData('/history',{action,scope,period});
    if(revision!==historyRevision)return;
    historic=result;renderHistory();
  }catch(e){if(revision===historyRevision)$('historyNote').textContent=e.message;}
  finally{
    if(revision===historyRevision){
      historySaving=false;
      for(const id of ['clearHistory','pauseHistory'])$(id).disabled=false;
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
$('clearHistory').onclick=()=>{if(confirm('清空本机所有日期、所有入口的流量历史？此操作无法撤销，不会重置仪表盘本次用量。'))loadHistory('clear')};
setInterval(()=>loadHistory(),15000);
