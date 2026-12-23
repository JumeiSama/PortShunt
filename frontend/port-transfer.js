'use strict';
// 导出仅使用打开弹窗时的勾选或筛选范围。导入完全独立于这个范围，
// 防止列表为空时无法恢复，或后台轮询改变已经核对过的导出集合。
(() => {
  const send = (action, body) => portPost('/ports/' + action, body);
  const t = message => window.psT?.(message) || message;
  const out = $('portExportDialog'), input = $('portImportDialog');
  let selection, review, text, choices, busy = false;
  const descriptions = {
    txt:'只包含代理地址。重新导入未绑定的端口时，需要手动指定节点。',
    csv:'包含地址、节点名、备注和标签。按唯一名称匹配，同名节点需要手动指定。',
    json:'推荐用于恢复端口映射。保存节点标识、端点摘要、备注和标签，不含代理凭据、规则和策略。'
  };

  function formatChanged() {
    const format = $('portFormat').value;
    $('portNotationField').hidden = format !== 'txt';
    $('portExportHint').textContent = descriptions[format];
  }
  $('portFormat').onchange = formatChanged;
  $('exportPorts').onclick = () => {
    const ports = Object.fromEntries(batchPorts().map(n => [n.id,n.localPort]));
    selection = {ports,ids:Object.keys(ports),host:portAddressHost()};
    $('portExportCount').textContent = selection.ids.length + ' 个端口';
    $('portExportStatus').textContent = '';
    formatChanged();
    out.showModal();
  };
  $('portExportCancel').onclick = () => out.close();
  $('portExportSave').onclick = async () => {
    if (busy) return;
    const format = $('portFormat').value;
    busy = out.inert = true;
    $('portExportStatus').textContent = '';
    try {
      const result = await send('export',{...selection,format:format === 'txt' ? $('portNotation').value : format});
      out.close();
      notify('已导出到 ' + result.path);
    } catch (error) {
      $('portExportStatus').textContent = error.message;
    } finally {
      busy = out.inert = false;
    }
  };

  const preview = $('portImportPreview'), file = $('portImportFile'), consent = $('portImportConsent');
  const match = $('portMatch'), picker = $('portMatchNode'), status = $('portImportStatus');
  const actions = {add:'新增',notes:'更新备注或标签',keep:'保持'};
  let nodes, sources, rows, shown;
  const label = n => [n.name, n.source || sources.get(n.subscriptionId) || t('手动节点'), n.id.slice(-6)].join(' · ');
  const labels = meta => [meta.note, ...meta.tags.map(tag => '#' + tag)].filter(Boolean).join(' · ') || '—';

  function enable() {
    $('portImportSave').disabled = busy || !review || !match.hidden
      || review.rows.some(row => row.issue) || review.rows.every(row => row.action === 'keep')
      || (review.lan && !consent.checked);
    $('portImportRefresh').hidden = !text;
    $('portMatchApply').disabled = !picker.value;
  }
  function invalidate() {
    review = null;
    match.hidden = $('portImportLan').hidden = true;
    consent.checked = false;
    status.textContent = '';
    status.removeAttribute('data-issue');
    preview.hidden = true;
    preview.replaceChildren();
    enable();
  }
  async function run(task) {
    if (busy) return;
    busy = input.inert = true;
    try {
      await task();
    } catch (error) {
      // 过期或占用失败后，先撤销确认资格。重新预览前不能再次提交旧版本。
      invalidate();
      status.textContent = error.message;
      status.setAttribute('data-issue','');
    } finally {
      busy = input.inert = false;
      enable();
    }
  }
  for (const modal of [input,out]) modal.oncancel = event => { if (busy) event.preventDefault(); };
  $('importPorts').onclick = () => {
    text = file.value = $('portImportFilename').textContent = '';
    choices = {};
    invalidate();
    input.showModal();
  };
  $('portImportCancel').onclick = () => input.close();
  input.onclose = () => {
    // 清空文件和备注预览。选择同一文件时也应重新触发 change。
    text = file.value = $('portImportFilename').textContent = '';
    picker.replaceChildren();
    choices = nodes = sources = rows = null;
    invalidate();
  };

  // 每次仅挂载一页预览和一个共用的节点选择框，避免几百个端口各建整份订阅选项。
  // 文件名、备注、节点名均是外部文本，单独转义并阻止词典误译。
  function more() {
    $('portImportMore')?.remove();
    const batch = rows.slice(shown,shown + 50);
    shown += batch.length;
    preview.insertAdjacentHTML('beforeend',batch.map(row => {
      // 展示后端本次预览实际匹配的名称，避免恰好在读取状态后订阅被刷新。
      const n = row.label && {name:row.label[0],source:row.label[1],id:row.id};
      const name = n ? label(n) : row.original || '—';
      const original = row.original && n && n.name !== row.original ? row.original + ' → ' : '';
      const meta = row.before ? labels(row.before) + ' → ' + labels(row.after) : labels(row.after);
      const lan = row.lan ? '<small>' + escapeHtml(t('允许局域网访问')) + '</small>' : '';
      const issue = row.issue ? '<small data-issue>' + escapeHtml(t(row.issue)) + '</small>' : '';
      return '<article><b>:' + row.port + '</b><div><span translate="no">' + escapeHtml(original+name) + '</span>'
        + (meta === '—' ? '' : '<small translate="no">' + escapeHtml(meta) + '</small>') + lan + issue + '</div>'
        + (row.selectable ? '<button class="link-button" type="button" data-port-match="' + row.port + '">'
          + escapeHtml(t('选择节点')) + '</button>' : '')
        + (row.issue ? '' : '<span>' + escapeHtml(t(actions[row.action])) + '</span>') + '</article>';
    }).join(''));
    if (shown < rows.length) {
      preview.insertAdjacentHTML('beforeend','<button class="link-button" type="button" id="portImportMore">'
        + escapeHtml(t('显示更多端口')) + ' · ' + shown + ' / ' + rows.length + '</button>');
      $('portImportMore').onclick = more;
    }
  }

  async function inspect() {
    invalidate();
    status.textContent = '正在检查端口和链路…';
    await refresh();
    nodes = new Map(appState.nodes.map(n => [n.id,n]));
    sources = new Map(appState.subscriptions.map(s => [s.id,s.name]));
    review = await send('import',{text,choices});
    const rank = row => row.issue ? 0 : row.action === 'keep' ? 2 : 1;
    rows = review.rows.slice().sort((a,b) => rank(a) - rank(b) || a.port - b.port);
    shown = 0;
    more();
    preview.hidden = false;
    preview.scrollTop = 0;
    const blocked = rows.filter(r => r.issue).length;
    $('portImportLan').hidden = !review.lan || !!blocked;
    status.toggleAttribute('data-issue',!!blocked);
    const summary = ['add','notes','keep'].map(key => {
      const count = rows.filter(row => !row.issue && row.action === key).length;
      return count ? t(actions[key]) + ' ' + count : '';
    }).filter(Boolean);
    if (blocked) summary.unshift(t('待解决') + ' ' + blocked);
    else if (review.running && rows.some(row => row.action === 'add')) summary.push(t('正在运行，确认后立即生效'));
    status.textContent = summary.join(' · ');
  }
  $('choosePortFile').onclick = () => file.click();
  file.onchange = () => {
    const selected = file.files[0];
    if (!selected) return;
    file.value = text = '';
    choices = {};
    $('portImportFilename').textContent = selected.name;
    run(async () => {
      invalidate();
      if (selected.size > 16 * 1024 * 1024) throw new Error('端口文件不能超过 16 MiB，请分批导出');
      try {
        text = new TextDecoder('utf-8',{fatal:true}).decode(await selected.arrayBuffer());
      } catch {
        throw new Error('请检查文件权限和 UTF-8 编码');
      }
      await inspect();
    });
  };
  $('portImportRefresh').onclick = () => run(inspect);
  preview.onclick = event => {
    const button = event.target.closest('[data-port-match]');
    if (!button) return;
    const port = Number(button.dataset.portMatch);
    match.hidden = false;
    match.dataset.port = port;
    $('portMatchLabel').textContent = ':' + port + ' · ' + t('本地节点');
    const options = [new Option(t('请选择节点'),'')];
    // 已有绑定只允许更新自己的备注和标签，不能把其他节点选入该端口。
    const occupied = rows.find(row => row.port === port).action !== 'add';
    for (const n of nodes.values()) {
      if (occupied ? n.enabled && n.localPort === port : !n.enabled) options.push(new Option(label(n),n.id));
    }
    if (options.length === 1) options[0].text = t('暂无可用节点，请先导入订阅');
    picker.replaceChildren(...options);
    picker.value = choices[port] || '';
    enable();
    picker.focus();
  };
  picker.onchange = consent.onchange = enable;
  $('portMatchApply').onclick = () => {
    if (!picker.value) return;
    choices[match.dataset.port] = picker.value;
    run(inspect);
  };
  $('portImportSave').onclick = () => run(async () => {
    await send('import',{text,choices,revision:review.revision,consent:consent.checked});
    input.close();
    await refresh();
    notify('端口映射已导入');
  });
})();
