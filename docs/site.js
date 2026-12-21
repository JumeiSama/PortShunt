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
const board = byId('demo').querySelector('.board');
const steps = [...byId('demo').querySelectorAll('.stepper button')];
const routes = [...byId('routes').querySelectorAll('button')];
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const stories = [
  ['两个浏览器，两条线路。', '给浏览器 A 填入端口 20001，连接香港。给浏览器 B 填入 20002，连接东京。'],
  ['系统换线，端口照旧。', '切换系统出口，看看浏览器 A 和 B 分别走哪条线路。'],
  ['没有代理选项，也能分流。', '开启 TUN 后，使用虚拟网卡的应用也能按规则选择出口。两个端口仍绑定原节点。'],
];
let current = -1, choice = 0;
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
  // 只有系统线路变化时才示意一次数据传递。固定端口保持静止，避免暗示浏览器跟着换线。
  if (!reduced.matches && (choice !== index || current === 2)) {
    const packet = board.querySelector('.packet');
    packet.getAnimations().forEach(animation => animation.cancel());
    packet.animate([{opacity:0, transform:'translateX(0)'}, {opacity:1, offset:.2},
      {opacity:0, transform:'translateX(' + (packet.parentElement.clientWidth - 10) + 'px)'}],
      {duration:620, easing:'ease-in-out'});
  }
  choice = index;
  const name = ['新加坡 03', '伦敦 04', '本机直连'][index];
  routes.forEach((el, i) => el.setAttribute('aria-pressed', String(i === index)));
  // 解说与当前选择同步。访客手动改成直连时，不再复述步骤预设的城市。
  if (current === 1) byId('sceneCopy').textContent = `系统当前使用${name}。浏览器 A 仍走香港，B 仍走东京。`;
  byId('exit').textContent = name;
  animateIn(byId('exit'));
  byId('hint').textContent = `系统已切换到${name}，两个固定端口保持原线路。`;
}
function stage(index) {
  if (index === current) return;
  const previous = current;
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
  } else selectExit(index === 1 && previous !== 2 ? 1 : choice);
}
selectButton('routes', (_, i) => selectExit(i));
// 演示完全由用户控制。滚动去读说明时，不会意外改掉刚选的线路。
steps.forEach((button, i) => button.addEventListener('click', () => stage(i)));
stage(0);
const menu = byId('menu');
function setMenu(open) {
  menu.setAttribute('aria-expanded', String(open));
}
menu.onclick = () => setMenu(menu.getAttribute('aria-expanded') !== 'true');
document.addEventListener('click', e => {
  if (!menu.contains(e.target)) setMenu(false);
});
document.addEventListener('keydown', e => {
  if (e.key === 'Escape' && menu.getAttribute('aria-expanded') === 'true') {
    setMenu(false);
    menu.focus();
  }
});
// 窄屏把功能说明放在预览图上方，切换时不会改变按钮排列。
const describe = b => { byId('featureCopy').textContent = b.querySelector('span').textContent; };
describe(document.querySelector('#tabs [aria-pressed=true]'));
selectButton('tabs', (b) => {
  describe(b);
  const img = document.getElementById('screen');
  const name = b.querySelector('b').textContent;
  animateIn(img);
  img.src = `assets/${b.dataset.image}.png?v=glass-0710`;
  img.alt = `PortShunt ${name}界面`;
  document.getElementById('full').href = document.getElementById('zoom').href = img.src;
  document.getElementById('caption').textContent = `${name} · 0.7.10 · 示例数据`;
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
