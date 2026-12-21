'use strict';
// 按操作单独注册；读回桌面端的真实状态，避免其他程序占用时误报成功。
(() => {
  const actions = {
    open:'显示主窗口', system:'打开系统代理页面', restore:'切换系统代理',
    tun:'切换 TUN', toggle:'切换多端口代理', test:'测试多端口延迟',
    rule:'规则模式', global:'全局模式', direct:'直连模式',
  };
  const validKeys = [...'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789', ...Array.from({length:12}, (_,i)=>'F'+(i+1))];
  const dialog = $('keyDialog'), letter = $('keyLetter'), grid = $('keyGrid');
  let current, state, saving = false;
  const modifiers = () => appState.platform === 'macos'
    ? {Ctrl:'Control', Alt:'Option', Shift:'Shift', Super:'⌘ Cmd'}
    : {Ctrl:'Ctrl', Alt:'Alt', Shift:'Shift', Super:'Win'};
  const caps = () => appState.platform === 'macos'
    ? {Ctrl:'⌃', Alt:'⌥', Shift:'⇧', Super:'⌘'} : modifiers();
  for (const key of validKeys) letter.add(new Option(key,key));

  function draw(result) {
    state = result;
    const {bindings,unavailable} = state;
    const count = Object.keys(bindings).length;
    $('keyCount').textContent = count ? '已绑定 ' + count + ' 项' : '未设置';
    $('keyStatus').textContent = unavailable.length ? '部分组合键被占用，点击对应操作可更换或重试。' : '';
    // 逐项保留按钮及焦点。更新组合键时，键盘用户可以继续 Tab 到下一项。
    for (const [id,title] of Object.entries(actions)) {
      let button = $('key-'+id);
      if (!button) {
        button = document.createElement('button');
        button.id = 'key-'+id;
        button.type = 'button';
        button.addEventListener('click',()=>edit(id));
        grid.append(button);
      }
      const binding = bindings[id];
      const warning = unavailable.includes(id);
      button.classList.toggle('unavailable',warning);
      const label = document.createElement('span');
      label.textContent = title + (warning ? ' · 未生效' : '');
      const keys = document.createElement('span');
      if (binding) {
        for (const key of binding.split('+')) {
          const cap = document.createElement('kbd');
          cap.textContent = caps()[key] || key;
          keys.append(cap);
        }
      } else keys.textContent = '未设置';
      button.replaceChildren(label, keys);
    }
  }

  $('shortcuts').addEventListener('toggle', async () => {
    if (!$('shortcuts').open || saving) return;
    try { draw(await api('/shortcuts',{method:'POST',body:{}})); }
    catch (error) { $('keyStatus').textContent = error.message; }
  });

  // 按顺序提交录制状态。快速关闭、重新打开对话框时旧请求不会覆盖新状态。
  let pending = Promise.resolve();
  function recording(active) {
    pending = pending.catch(()=>{}).then(()=>api('/shortcuts',{method:'POST',body:{recording:active}}));
    return pending;
  }
  // WebView 重载时旧页面不一定发出 close，重置录制状态以恢复全局操作。
  if (window.__PORTSHUNT_UI__) recording(false).catch(error=>notify(error.message));
  window.addEventListener('portshunt:bound-key', ({detail})=>{
    if (!dialog.open || saving || !state.bindings[detail]) return;
    const parts = state.bindings[detail].split('+');
    letter.value = parts.pop();
    for (const button of $('keyModifiers').children) {
      button.setAttribute('aria-pressed',String(parts.includes(button.dataset.mod)));
    }
    $('keyMessage').textContent = detail === current ? '这是当前组合键。' : '该组合键已用于「'+actions[detail]+'」。';
  });
  dialog.addEventListener('close',()=>recording(false).catch(error=>notify(error.message)));
  async function edit(id) {
    if (dialog.open || saving) return;
    try { await recording(true); }
    catch(error) { notify(error.message); return; }
    if (dialog.open) return;
    current = id;
    const binding = state.bindings[id];
    const parts = binding ? binding.split('+') : ['Ctrl','Alt',''];
    $('keyTitle').textContent = actions[id];
    $('keyClear').hidden = !binding;
    $('keyMessage').textContent = '';
    letter.value = parts.pop();
    $('keyModifiers').replaceChildren();
    for (const [key,title] of Object.entries(modifiers())) {
      const button = document.createElement('button');
      button.type = 'button';
      button.dataset.mod = key;
      button.textContent = title;
      button.setAttribute('aria-pressed',String(parts.includes(key)));
      button.onclick = () => button.setAttribute('aria-pressed',String(button.getAttribute('aria-pressed') !== 'true'));
      $('keyModifiers').append(button);
    }
    dialog.showModal();
  }
  // 仅对话框打开时接收组合键。系统截获的按键仍可用按钮选取，避免依赖键盘监听权限。
  dialog.addEventListener('keydown',event=>{
    if (saving || !(event.ctrlKey || event.altKey || event.metaKey)) return;
    const key = event.code.replace(/^(Key|Digit)/,'');
    if (!validKeys.includes(key)) return;
    event.preventDefault();
    const active = {Ctrl:event.ctrlKey,Alt:event.altKey,Super:event.metaKey,Shift:event.shiftKey};
    for (const button of $('keyModifiers').children) {
      button.setAttribute('aria-pressed',String(active[button.dataset.mod]));
    }
    letter.value = key;
    $('keyMessage').textContent = '';
  });
  async function save(binding) {
    if (saving) return;
    saving = true;
    for (const control of $('keyForm').elements) control.disabled = true;
    try {
      draw(await api('/shortcuts',{method:'POST',body:{action:current,binding}}));
      dialog.close();
      notify(binding ? '快捷键已生效' : '已解除快捷键');
    } catch(error) {
      $('keyMessage').textContent = error.message;
    } finally {
      for (const control of $('keyForm').elements) control.disabled = false;
      saving = false;
    }
  }
  $('keyForm').onsubmit = e => {
    e.preventDefault();
    const mods = [...$('keyModifiers').querySelectorAll('[aria-pressed=true]')].map(b=>b.dataset.mod);
    if (!mods.some(m=>m!=='Shift')) {
      $('keyMessage').textContent = '至少选择一个 Shift 以外的修饰键。';
      return;
    }
    save([...mods,letter.value].join('+'));
  };
  $('keyClear').onclick = () => save(null);
  $('keyCancel').onclick = () => dialog.close();
  dialog.oncancel = e => { if (saving) e.preventDefault(); };
})();
