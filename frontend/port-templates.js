'use strict';
// 多端口页可按来源、标签、收藏筛选。模板始终描述全部已选端口，不能把过滤掉的
// 浏览器身份当作用户要求释放的端口。全部差异和生效前的检查都由 Rust 从同一份快照生成。
(() => {
  const desk = $('portTemplates'), pick = $('templateChoice');
  const name = $('templateName'), status = $('templateStatus'), consent = $('templateConsent');
  const changed = $('templateOnlyChanges'), table = $('templateRows');
  const h = escapeHtml, t = text => window.psT?.(text) || text, tr = text => h(t(text));
  // 读取超时时确保能再次打开或关闭窗口。写入请求由后端事务决定结果，不能在本地宣称已取消。
  const post = (action, fields = {}) => api('/port-templates', {
    method:'POST',body:{action,...fields},
    signal:['list','preview'].includes(action)?AbortSignal.timeout(15000):undefined
  });
  const actions = {add:'新增',remove:'移除',route:'更换线路',notes:'更新备注或标签',keep:'保持'};
  let book, review, busy = false, rows, pageEnd;
  const conflict = () => review?.rows.some(r => r.issue);
  const different = () => review?.rows.some(r => r.action !== 'keep');
  const label = id => {
    const item = review.labels[id];
    if (!item) return '<span class="pt-fail">' + tr('失效节点') + ' · ' + h(id.slice(-6)) + '</span>';
    // 同名节点即使来自同一订阅也得能分辨。六位 ID 便于核对，悬停可读完整标识，
    // 非受信的源名称、节点名、备注与标签全部独立转义，避免被翻译器改写。
    const [node,source] = item;
    const title = [node,source || t('手动节点'),id].join(' · ');
    return '<span translate="no" title="' + h(title) + '">' + h(node) +
      ' <small>· ' + h(source || t('手动节点')) + ' · ' + h(id.slice(-6)) + '</small></span>';
  };
  const path = ids => ids.map(label).join(' <span aria-hidden="true">→</span> ');

  function binding(entry) {
    if (!entry) return '<span class="pt-none">—</span>';
    const {id,route,paths,note,tags} = entry, auto = route.candidates.length > 0;
    const active = paths.find(p => p.at(-1) === (route.selected || id));
    const output = active ? path(active) : label(id) + ' · <span class="pt-fail">' + tr('链路已阻断') + '</span>';
    let html = '<div class="pt-exit">' + output + '</div>';
    if (auto) {
      html += '<details><summary>' + tr('自动切换') + ' · ' + tr('候选') + ' ' + route.candidates.length +
        '</summary><div>' + tr('主线路') + ' · ' + (paths[0] ? path(paths[0]) : label(id)) + '</div>';
      route.candidates.forEach((key,index) => {
        html += '<div>' + tr('候选') + ' ' + (index + 1) + ' · ' +
          (paths[index+1] ? path(paths[index+1]) : label(key)) + '</div>';
      });
      html += '</details>';
    }
    if (note || tags.length) html += '<div class="pt-notes" translate="no">' +
      h([note,...tags.map(tag => '#' + tag)].filter(Boolean).join(' · ')) + '</div>';
    return html;
  }

  function item(row) {
    const error = row.issue ? '<div class="pt-error pt-fail">' + tr(row.issue) + '</div>' : '';
    return '<div class="pt-row" data-change="' + h(row.issue ? 'error' : row.action) + '">' +
      '<div><b translate="no">:' + Number(row.port) + '</b><em>' + tr(actions[row.action]) + '</em></div>' +
      '<div>' + binding(row.before) + '</div><div>' + binding(row.after) + '</div>' + error + '</div>';
  }

  // 大订阅分段构建 DOM，先让用户看到所有冲突和变化。列表中隐藏的行依旧参与后端校验。
  function nextPage() {
    $('templateMore')?.remove();
    const batch = rows.slice(pageEnd,pageEnd + 50);
    pageEnd += batch.length;
    table.insertAdjacentHTML('beforeend',batch.map(item).join(''));
    if (pageEnd < rows.length) {
      table.insertAdjacentHTML('beforeend','<button class="link-button" id="templateMore">' +
        tr('显示更多端口') + ' · ' + pageEnd + ' / ' + rows.length + '</button>');
      $('templateMore').onclick = nextPage;
    }
  }

  function showRows() {
    $('templateScroll').scrollTop = 0;
    if (!review) {
      table.innerHTML = '<div class="pt-empty">' +
        tr(book?.templates.length ? '暂时无法读取模板，请重新检查。' :
          book?.current ? '为当前端口组合取个名字，即可保存第一份模板。' :
          '请先从全部节点中加入端口，再保存组合。') + '</div>';
      return;
    }
    const priority = row => row.issue ? 0 : row.action === 'keep' ? 2 : 1;
    rows = review.rows.filter(row => !changed.checked || priority(row)<2)
      .sort((a,b) => priority(a) - priority(b) || a.port - b.port);
    pageEnd = 0;
    table.innerHTML = '<div class="pt-row pt-columns"><span>' + tr('端口') + '</span><span>' +
      tr('当前出口') + '</span><span>' + tr('模板出口') + '</span></div>';
    nextPage();
  }

  function enable() {
    const blocked = busy || !review || conflict() || (review.requiresConsent && !consent.checked);
    $('templateApply').disabled = blocked || !different();
    $('templateStart').disabled = blocked;
    // 有端口时始终允许尝试保存。空名称交给表单提示并把焦点送回输入框。
    $('templateSave').disabled = busy || !book?.current;
    $('templateSave').classList.toggle('button-primary',!!book?.current && !book.templates.length);
    $('templateRemove').hidden = !book?.templates.length;
    pick.closest('.pt-tools').hidden = !book?.templates.length && !!book;
    $('templateReload').disabled = busy;
    name.disabled = !book?.current;
    $('templateRemove').disabled = busy || !pick.value;
    pick.disabled = busy || !book?.templates.length;
    $('templateClose').disabled = busy;
  }

  function report(text = '',error = false) {
    status.textContent = t(text);
    status.classList.toggle('pt-fail',error);
  }

  async function run(task) {
    if (busy) return;
    busy = true;
    // 只锁定会更改当前任务的控件，状态行不设 inert，读屏可读到完成或失败原因。
    consent.disabled = changed.disabled = true;
    desk.setAttribute('aria-busy','true');
    enable();
    try { await task(); }
    catch (error) { report(error.message,true); }
    finally {
      consent.disabled = changed.disabled = false;
      busy = false;
      desk.removeAttribute('aria-busy');
      enable();
    }
  }

  function paint() {
    const count = kind => review.rows.filter(r => r.action === kind).length;
    const blocked = review?.rows.filter(r => r.issue).length;
    const hasChanges = !!different();
    $('templateApply').hidden = !review || !hasChanges;
    $('templateApply').classList.toggle('button-primary',!!review?.running);
    $('templateStart').hidden = !review || review.running;
    $('templateStart').textContent = t(hasChanges ? '应用并启动' : '启动多端口代理');
    $('templateImpact').hidden = !review;
    $('templateConsentRow').hidden = !review?.requiresConsent || !!blocked;
    $('templateFilter').hidden = !hasChanges;
    changed.checked = hasChanges;
    consent.checked = false;
    const reserved = review?.reserved || [];
    $('templateReserved').textContent = reserved.length ? t('待重绑端口继续保留') + ' · ' + reserved.join('、') : '';
    $('templateSummary').innerHTML = !review ? '' :
      ['add','remove','route','notes','keep'].filter(key => count(key)).map(key =>
        '<span>' + tr(actions[key]) + ' <b>' + count(key) + '</b></span>').join('');
    if (blocked) $('templateSummary').insertAdjacentHTML('afterbegin',
      '<span class="pt-fail">' + tr('冲突') + ' <b>' + blocked + '</b></span>');
    if (blocked) report('请先解决冲突，所有端口均保持原状。',true);
    else if (review) {
      const mode = review.running ? (hasChanges ? '正在运行，确认后立即生效' : '当前组合与模板一致') :
        (review.allowLan ? '启动后允许局域网访问' : '启动后仅限本机访问');
      report(review.requiresConsent?'请先勾选确认，再应用模板。':mode);
    } else report(book?.current ? '输入名称，保存当前端口组合。' : '暂无已选端口');
    $('templateSelectPorts').hidden=!book || !!book.current;
    showRows();
    enable();
  }

  async function preview() {
    review = null;
    report('正在检查端口和链路…');
    try {
      if (pick.value) review = await post('preview',{id:pick.value});
    } finally { paint(); }
  }

  async function load(preferred) {
    book = await post('list');
    $('templateCurrent').textContent = book.current;
    pick.replaceChildren(...book.templates.map(item => new Option(item.name + ' · ' + item.count, item.id)));
    if (book.templates.some(item => item.id === preferred)) pick.value = preferred;
    else if (!book.templates.length) {
      const placeholder = new Option(t('暂无模板'),'');
      pick.add(placeholder);
    }
    await preview();
  }

  $('openPortTemplates').onclick = () => {
    if (busy || desk.open) return;
    const recent = pick.value;
    book = review = null;
    name.value = '';
    name.setCustomValidity('');
    $('templateCurrent').textContent = '—';
    pick.replaceChildren();
    paint();
    report('正在读取端口模板…');
    desk.showModal();
    run(() => load(recent)).then(() => {
      if (desk.open) (book?.templates.length ? pick : name).focus();
    });
  };
  $('templateClose').onclick = () => desk.close();
  desk.oncancel = event => { if (busy) event.preventDefault(); };
  pick.onchange = () => run(preview);
  $('templateReload').onclick = () => run(() => load(pick.value));
  changed.onchange = showRows;
  consent.onchange = () => {
    enable();
    if (review?.requiresConsent) report(consent.checked ? '已确认，可以应用模板。' : '请先勾选确认，再应用模板。');
  };
  name.oninput = () => {name.setCustomValidity('');enable();};
  name.oninvalid = () => report('请输入模板名称',true);
  $('templateSelectPorts').onclick=()=>{desk.close();setScope('all');$('searchNodes').focus();};

  $('templateSaveForm').onsubmit = event => {
    event.preventDefault();
    if ($('templateSave').disabled) return;
    if (!name.value.trim()) {
      name.setCustomValidity(t('请输入模板名称'));
      name.reportValidity();
      return;
    }
    run(async () => {
      report('正在保存端口模板…');
      const {id} = await post('save',{name:name.value.trim(),revision:book.revision});
      name.value = '';
      await load(id);
      if (!conflict()) report('端口模板已保存');
    });
  };

  $('templateRemove').onclick = () => {
    const selected = book?.templates.find(item => item.id === pick.value);
    if (!selected || busy) return;
    const dialog = $('templateConfirm');
    $('templateDeleteName').textContent = selected.name;
    $('templateKeep').onclick = () => dialog.close();
    $('templateDelete').onclick = () => {
      dialog.close();
      run(async () => {
        await post('remove',{id:selected.id});
        await load();
        if (!conflict()) report('端口模板已删除');
      });
    };
    dialog.showModal();
    $('templateKeep').focus();
  };

  async function apply(start) {
    if (!review || (start ? $('templateStart') : $('templateApply')).disabled) return;
    const {id,revision} = review;
    run(async () => {
      report('正在应用端口模板…');
      try {
        await post('apply',{id, revision, start, consent:consent.checked});
      } catch (error) {
        // 释放外部占用后重查即可继续。任何失败都丢弃旧确认，不能把一次勾选
        // 沿用到自动切换或订阅更新后的另一组出口。
        review = null;
        paint();
        await load(id).catch(() => {});
        await refresh();
        throw error;
      }
      desk.close();
      picked.clear();
      setScope('selected');
      await refresh();
      notify(t(start ? '端口模板已应用，多端口代理已启动' : '端口模板已应用'));
    });
  }
  $('templateApply').onclick = () => apply(false);
  $('templateStart').onclick = () => apply(true);
})();
