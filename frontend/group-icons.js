'use strict';
// 样式仅影响本机展示。订阅更新或重命名后仍按稳定 ID 查找，永不改写组名、
// 选择请求、规则匹配和测速缓存。默认项与逐订阅项分开存，删除覆盖即可恢复继承。
const groupIcons = (() => {
  const shapes=new Map(), symbols=new Map();
  for (const [name,emoji,color,light,paths,art] of window.psGroupSymbols) {
    shapes.set(name,{color,light,paths,art});
    for (const char of emoji) symbols.set(char,name);
  }
  delete window.psGroupSymbols;
  const styles={A:'单色线框',B:'双色剪影',C:'浅色圆角底'};
  const storage=id=>'portshunt-icons-v1:'+(id || '');
  const preference=id=>{
    try {
      const stored=localStorage.getItem(storage(id));
      if (Object.prototype.hasOwnProperty.call(styles,stored)) return stored;
    } catch { /* 无本地存储权限时，列表仍可正常渲染。 */ }
  };
  const style=id=>(id && preference(id)) || preference('') || 'B';
  // 分组名没有图形时按用途补充。短英文词需有明确边界，避免 mail 误判为 AI。
  const aliases=[
    [/微软|microsoft|windows|office|outlook/i,'AppWindow'],[/苹果|apple|icloud/i,'Apple'],
    [/电报|電報|telegram|\btg\b/i,'Send'],[/netflix|disney|流媒[体體]|影视|影視|电影|電影/i,'Clapperboard'],
    [/youtube|视频|影片|bilibili|哔哩|抖音|tiktok/i,'Play'],[/音乐|音樂|spotify/i,'Music'],
    [/游戏|遊戲|steam|xbox|playstation/i,'Gamepad2'],[/github/i,'Github'],[/google|谷歌/i,'Chrome'],
    [/人工智能|chatgpt|gemini|claude|copilot|openai|(?:^|[^a-z])ai(?![a-z])/i,'Sparkles'],
    [/自动|自動|延迟|延遲|测速|測速|url-test|auto/i,'Zap'],[/负载|負載|balance/i,'Scale'],
    [/故障|备用|備用|fallback/i,'LifeBuoy'],[/直连|直連|绕过|繞過|direct/i,'Target'],
    [/广告|廣告|拒绝|拒絕|拦截|攔截|reject|block/i,'ShieldBan'],[/漏网|漏網|兜底|其他|其它|final/i,'Fish'],
    [/云|雲|cloud|onedrive/i,'Cloud'],[/全球|海外|国外|國外|国际|國際|global/i,'Globe'],
    [/节点|節點|代理|线路|線路|proxy|select/i,'Plane']
  ];
  // 只提取完整的首个表情，保留 VS16、肤色和 ZWJ 家庭组合的边界。
  // 地区旗帜是两个区域指示符，用客户端已有的离线旗帜资源跨平台显示。
  const prefix=/^(\p{Regional_Indicator}{2}|\p{Extended_Pictographic}[\uFE0E\uFE0F]?\p{Emoji_Modifier}?(?:\u200D\p{Extended_Pictographic}[\uFE0E\uFE0F]?\p{Emoji_Modifier}?)*)\s*/u;
  function icon(key,variant) {
    const {color,light,paths,art}=shapes.get(key);
    const solid=variant==='B' && art;
    return `<span class="group-glyph variant-${variant}${solid?' solid':''}" aria-hidden="true" style="--hue:${color};--light:${light}"><svg viewBox="0 0 24 24">${solid || paths}</svg></span>`;
  }
  function label(raw,variant,node=false) {
    const text=raw.trim();
    const match=text.match(prefix), glyph=match?.[1];
    const tail=match?text.slice(match[0].length):text;
    // 节点不推断组名。只替换地区旗帜，解决缺少地区字形时显示方框的问题。
    if (node && !/^\p{Regional_Indicator}{2}$/u.test(glyph||'')) return escapeHtml(raw);
    let key, image;
    if (glyph && /^\p{Regional_Indicator}{2}$/u.test(glyph)) {
      const code=Array.from(glyph,c=>String.fromCharCode(c.codePointAt(0)-0x1f1e6+65)).join('');
      image=`<span class="exit-flag group-flag" data-code="${flagCode(code)}" aria-hidden="true"></span>`;
    } else if (glyph) {
      key=symbols.get(Array.from(glyph)[0]);
      // 未归类表情仍保留原字符，避免用错误的图形覆盖用户自定义语义。
      if (!key) return escapeHtml(raw);
    } else key=aliases.find(([pattern])=>pattern.test(text))?.[1] || 'Layers';
    const caption=tail ? escapeHtml(tail) : `<span class="glyph-caption">${escapeHtml(text)}</span>`;
    return (image || icon(key,variant))+caption;
  }

  const desk=$('groupIcons'), scope=$('iconScope'), status=$('iconStatus');
  function paint() {
    const id=scope.value, override=preference(id);
    for (const button of $('iconStyles').children) {
      button.setAttribute('aria-pressed',String(button.dataset.style===style(id)));
    }
    $('inheritIcons').hidden=!id || !override;
    status.textContent=id&&!override?'跟随默认样式':'已选样式即时生效';
  }
  function choose(variant) {
    try {
      if (variant) localStorage.setItem(storage(scope.value),variant);
      else localStorage.removeItem(storage(scope.value));
    } catch {
      status.textContent='无法保存图标偏好';
      return;
    }
    paint();
    renderSystemProxy();
  }
  $('openGroupIcons').onclick=()=>{
    scope.replaceChildren(new Option(window.psT?.('默认样式') || '默认样式',''),
      ...appState.subscriptions.map(s=>new Option(s.name,s.id)));
    $('iconStyles').innerHTML=Object.entries(styles).map(([variant,title])=>
      `<button data-style="${variant}"><strong>${variant}</strong><span>${title}</span><span class="glyph-sample">${['Plane','Globe','Sparkles','Clapperboard','Send','Cloud'].map(key=>icon(key,variant)).join('')}</span></button>`
    ).join('');
    paint();
    desk.showModal();
  };
  $('iconStyles').onclick=event=>{
    const button=event.target.closest('button[data-style]');
    if (button) choose(button.dataset.style);
  };
  $('inheritIcons').onclick=()=>choose(null);
  scope.onchange=paint;
  $('closeGroupIcons').onclick=()=>desk.close();
  return {label,style};
})();
