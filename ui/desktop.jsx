import { Switch } from '@/components/liquid-glass/controls/Switch';
import { getGlassRuntime } from '@/components/liquid-glass/controls/glass/runtime';
import { enhance, choices, action } from './controls';

const byId = id => document.getElementById(id);
const settings = [];
function toggle(source, label, kind) {
  const field = source.querySelector('input');
  const note = source.querySelector('small');
  const read = () => field ? field.checked : source.getAttribute(source.id === 'switchTun' ? 'aria-pressed' : 'aria-checked') === 'true';
  const disabled = () => (field || source).disabled;
  let requested, revision = 0;
  const sync = enhance(source, 'flip ' + kind, host => {
    const checked = read();
    // 滑块在松手时先响应。若后端拒绝请求或用户取消授权，按实际值重置其内部弹簧。
    // 托盘操作也从同一个状态源回读，防止出现两个互相矛盾的开关。
    if (requested !== undefined && !disabled()) {
      if (checked !== requested) revision++;
      requested = undefined;
    }
    host.classList.toggle('attention', source.classList.contains('warning'));
    host.dataset.on = String(checked);
    return <Switch key={revision} label={label} labelSide="left" description={note?.textContent}
      size={field ? 'md' : 'sm'} color="#087f65"
      theme={document.documentElement.dataset.theme === 'black' || kind === 'rail' ? 'dark' : 'light'}
      checked={checked} disabled={disabled()} onChange={next => {
        if (read() === next || disabled()) return;
        requested = next;
        (field || source).click();
        // 无订阅等提前返回的操作也要回滚，不能依赖下一次轮询。
        sync();
      }} />;
  });
  if (field) settings.push(sync);
  return sync;
}

// Switch 只把轨道绘在共享画布上。先初始化上游渲染器，初始化异常时保留现有原生控件，
// 避免禁用硬件加速的 WebView 出现看不见的网络开关。
function mountSwitches() {
  getGlassRuntime();
  const switches = [
    toggle(byId('proxyButton'), '系统代理', 'rail'),
    toggle(byId('serviceButton'), '多端口代理', 'rail'),
    toggle(byId('switchTun'), 'TUN', 'system-tun'),
    toggle(byId('dashTun'), '虚拟网卡 TUN', 'switch-tile'),
    ...Array.from(document.querySelectorAll('.setting-toggle'), label =>
      toggle(label, label.querySelector('b').textContent, 'preference'))
  ];
  // checked 是 DOM 属性而非 HTML 特性，偏好从后端写回时由渲染函数显式通知。
  document.addEventListener('portshunt:settings', () => settings.forEach(sync => sync()));
  new MutationObserver(() => switches.forEach(sync => sync())).observe(document.documentElement,
    {attributes:true, attributeFilter:['data-theme']});
}

try { mountSwitches(); }
catch (error) { console.warn('无法初始化滑动开关',error); }
for (const id of ['dashModes','modes']) choices(byId(id), 'sm');
for (const id of ['dashDelay','addPort']) action(byId(id));
