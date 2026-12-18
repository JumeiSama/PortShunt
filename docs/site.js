'use strict';
// 路由示意只更新系统这一行，访客可以直接观察固定端口和出口的对应关系。
function selectButton(id, onSelect) {
  const host = document.getElementById(id);
  host.addEventListener('click', (e) => {
    const button = e.target.closest('button');
    if (!button) return;
    const choices = Array.from(host.querySelectorAll('button'));
    choices.forEach((b) => b.setAttribute('aria-pressed', String(button === b)));
    onSelect(button, choices.indexOf(button));
  });
}
const byId = (id) => document.getElementById(id);
const demo = byId('demo'),
  board = demo.querySelector('.board'),
  scene = demo.querySelector('.scene');
const hero = document.querySelector('.hero'),
  object = hero.querySelector('.object'),
  lights = hero.querySelector('.lights');
const shot = document.querySelector('.split figure');
const steps = [...demo.querySelectorAll('.stepper button')];
const routes = [...byId('routes').querySelectorAll('button')];
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const stories = [
  ['两个浏览器，两条线路。', '从不同订阅里各选一个节点，让浏览器 A 和 B 使用各自的本地端口。'],
  ['系统换线，端口照旧。', '切换下方的系统出口，看看浏览器 A 和 B 分别走哪条线路。'],
  ['没有代理选项，也能分流。', '开启 TUN 后，使用虚拟网卡的应用也能按规则选择出口。两个端口仍绑定原节点。'],
];
let current = -1,
  choice = 0,
  motion = false,
  tick = 0;
function animateIn(element) {
  if (!reduced.matches && element.animate)
    element.animate(
      [
        { opacity: 0.35, transform: 'translateY(9px)' },
        { opacity: 1, transform: 'translateY(0)' },
      ],
      { duration: 340, easing: 'ease-out' },
    );
}
function selectExit(index) {
  choice = index;
  const name = ['新加坡 03', '伦敦 04', '本机直连'][index];
  routes.forEach((el, i) => el.setAttribute('aria-pressed', String(i === index)));
  // 解说与当前选择同步。访客手动改成直连时，不再复述滚动演示预设的城市。
  if (current === 1) byId('sceneCopy').textContent = `系统当前使用${name}。浏览器 A 仍走香港，B 仍走东京。`;
  byId('exit').textContent = name;
  animateIn(byId('exit'));
  byId('hint').textContent = `系统已切换到${name}，两个固定端口保持原线路。`;
}
function stage(index) {
  if (index === current) return;
  current = index;
  board.dataset.stage = index;
  steps.forEach((el, i) => el.setAttribute('aria-pressed', String(i === index)));
  byId('sceneTitle').textContent = stories[index][0];
  byId('sceneCopy').textContent = stories[index][1];
  byId('source').textContent = index === 2 ? '其他应用' : '系统应用';
  byId('via').textContent = index === 2 ? 'TUN' : '代理组';
  animateIn(byId('sceneTitle'));
  animateIn(byId('via'));
  if (index === 0) {
    selectExit(0);
    byId('hint').textContent = '交互演示 · 试着切换系统出口，观察两个固定端口。';
  } else selectExit(index === 1 ? 1 : choice);
}
selectButton('routes', (_, i) => selectExit(i));
// 只在滚动跨过分段边界时更换出口，保证访客手动选择后不会被下一帧覆盖。
steps.forEach(
  (button, i) =>
    (button.onclick = () => {
      if (!motion) {
        stage(i);
        return;
      }
      const top = demo.getBoundingClientRect().top + scrollY;
      window.scrollTo({
        top: top + (demo.offsetHeight - scene.offsetHeight) * [0.05, 0.48, 0.91][i],
        behavior: 'smooth',
      });
    }),
);
const clamp = (v) => Math.min(1, Math.max(0, v));
function paint() {
  tick = 0;
  if (!motion) return;
  const rect = demo.getBoundingClientRect(),
    h = scene.offsetHeight;
  const progress = clamp(-rect.top / Math.max(1, rect.height - h));
  const depth = clamp(scrollY / hero.offsetHeight);
  lights.style.transform = `translate(-50%, -50%) translateY(${depth * 74}px) scale(${1 + depth * 0.1})`;
  object.style.transform = `translateY(${depth * 133}px) scale(${1 + depth * 0.32}) rotate(${depth * 23}deg)`;
  if (rect.top < innerHeight && rect.bottom > 0) {
    stage(progress < 0.29 ? 0 : progress < 0.68 ? 1 : 2);
    const entry = 1 - clamp(rect.top / innerHeight);
    board.style.transform = `translateY(${(1 - entry) * 78}px) scale(${0.91 + 0.09 * entry + 0.035 * progress})`;
    board.style.opacity = String(0.15 + 0.85 * entry);
  }
  const distance = shot.parentElement.getBoundingClientRect().top / innerHeight;
  shot.style.transform = `translateY(${Math.min(1, Math.max(-1, distance)) * 62}px)`;
}
function schedule() {
  if (!tick && motion) tick = requestAnimationFrame(paint);
}
function layout() {
  // 小高度横屏、放大文字和减弱动态效果时保留直接点击，防止固定的舞台遮住内容。
  motion =
    !reduced.matches && innerHeight > 650 && scene.firstElementChild.offsetHeight + 102 < innerHeight;
  document.documentElement.classList.toggle('motion', motion);
  if (!motion) {
    for (const item of [board, object, lights, shot]) item.removeAttribute('style');
  }
  schedule();
}
stage(0);
layout();
addEventListener('scroll', schedule, { passive: true });
addEventListener('resize', layout);
reduced.addEventListener('change', layout);
selectButton('tabs', (b) => {
  const img = document.getElementById('screen');
  const name = b.querySelector('b').textContent;
  animateIn(img);
  img.src = `assets/${b.dataset.image}.png?v=anonymous-066`;
  img.alt = `PortShunt ${name}界面`;
  document.getElementById('full').href = document.getElementById('zoom').href = img.src;
  document.getElementById('caption').textContent = `${name} · 0.6.6 源码预览 · 示例数据`;
});
document.getElementById('copy').onclick = async function () {
  try {
    await navigator.clipboard.writeText('127.0.0.1:20001');
    this.textContent = '已复制';
  } catch {
    this.textContent = '127.0.0.1:20001';
  }
  setTimeout(() => (this.textContent = '复制示例地址'), 2500);
};
