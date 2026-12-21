import { useState, useEffect } from 'react';
import { createRoot } from 'react-dom/client';
import { GlassTabs } from '@/components/liquid-glass/glass-tabs';
import { Switch } from '@/components/liquid-glass/controls/Switch';
import { getGlassRuntime } from '@/components/liquid-glass/controls/glass/runtime';
import { action, choices } from './controls';

const scheme = matchMedia('(prefers-color-scheme:dark)');
const theme = () => document.documentElement.classList.toggle('dark', scheme.matches);
scheme.addEventListener('change', theme);
theme();
action(document.querySelector('.cta'));
// 主页图片和链接保留在 HTML 中，爬虫、禁用脚本及低性能设备仍能直接查看仪表盘。
// 切换时克隆原图的尺寸和主题资源；预解码成功才替换，避免慢网下闪白或出现旧请求覆盖新图。
const en = document.documentElement.lang === 'en';
const stage = document.querySelector('.showcase');
const initial = stage.querySelector('picture');
const viewer = initial.closest('a');
const original = initial.querySelector('img');
const previewHost = document.getElementById('previewModes');
const previews = [
  {value:'dashboard', label:en ? 'Overview' : '仪表盘'},
  {value:'ports', label:en ? 'Ports' : '多端口', alt:en ? 'Nodes with assigned proxy ports' : '按订阅分组的节点和固定端口'},
  {value:'system', label:en ? 'Routing' : '系统代理', alt:en ? 'System proxy, TUN and routing groups' : '系统代理、TUN 开关和代理组'},
  {value:'dashboard-black', label:en ? 'Black' : '纯黑', alt:en ? 'Dashboard with the pure black theme' : '纯黑色主题下的仪表盘'}
];
function followImage(img) {
  // picture 在系统外观变化时会自行更换资源，查看大图也要跟随实际显示的文件。
  const follow = () => {
    if (viewer.contains(img)) viewer.href = img.currentSrc || img.src;
  };
  img.addEventListener('load', follow);
  follow();
}
followImage(original);
function Preview() {
  const [value, setValue] = useState('dashboard');
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    previewHost.hidden = false;
    const item = previews.find(entry => entry.value === value);
    setFailed(false);
    if (viewer.dataset.current === value) return;
    let cancelled = false;
    const next = initial.cloneNode(true);
    const img = next.querySelector('img');
    if (item.alt) {
      next.querySelector('source').remove();
      img.src = original.src.replace('dashboard.png', value + '.png');
      img.alt = item.alt;
    }
    viewer.setAttribute('aria-busy', 'true');
    img.decode().then(() => {
      if (cancelled) return;
      viewer.replaceChildren(next);
      viewer.dataset.current = value;
      viewer.setAttribute('aria-label', en ? 'Enlarge ' + item.label : '查看' + item.label + '大图（示例数据）');
      followImage(img);
      if (!matchMedia('(prefers-reduced-motion: reduce)').matches)
        next.animate([{opacity:.6, translate:'0 5px'}, {opacity:1, translate:'0 0'}], {duration:220,easing:'ease-out'});
    }).catch(() => {
      if (!cancelled) setFailed(true);
    }).finally(() => {
      if (!cancelled) viewer.removeAttribute('aria-busy');
    });
    return () => { cancelled = true; viewer.removeAttribute('aria-busy'); };
  }, [value]);
  return <>
    <GlassTabs size="lg" aria-label={en ? 'App preview' : '界面预览'} options={previews} value={value} onValueChange={setValue} />
    {failed && <span role="status">{en ? 'Preview unavailable' : '图片加载失败，请切换重试'}</span>}
  </>;
}
viewer.dataset.current = 'dashboard';
createRoot(previewHost).render(<Preview />);

// 演示只改变页面中一条线路的标注。步骤按钮与滑块双向同步，不操作访客的网络。
const steps = document.querySelectorAll('.stepper button');
function DemoSwitch() {
  const active = () => steps[2].getAttribute('aria-pressed') === 'true';
  const [on, setOn] = useState(active);
  useEffect(() => {
    const observer = new MutationObserver(() => setOn(active()));
    observer.observe(steps[2], {attributes:true, attributeFilter:['aria-pressed']});
    return () => observer.disconnect();
  }, []);
  return <Switch checked={on} color="#087f65" label="模拟 TUN" labelSide="left"
    onChange={next => steps[next ? 2 : 1].click()} />;
}
// 渲染器异常时，页面原有的三个演示步骤仍可独立操作。
// 英文首页共用实图预览和下载按钮，不包含中文分流演示。
if (document.getElementById('routes')) {
  choices(document.getElementById('routes'), 'lg');
  getGlassRuntime().then(() => {
    createRoot(document.getElementById('demoTun')).render(<DemoSwitch />);
  }).catch(error => console.warn('无法初始化演示滑块',error));
}
