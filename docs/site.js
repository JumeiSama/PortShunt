'use strict';
// 路由示意只更新系统这一行，访客可以直接观察固定端口和出口的对应关系。
function selectButton(id,onSelect){
  const host=document.getElementById(id);
  host.addEventListener('click',e=>{
    const button=e.target.closest('button');if(!button)return;
    const choices=Array.from(host.querySelectorAll('button'));
    choices.forEach(b=>b.setAttribute('aria-pressed',String(button===b)));
    onSelect(button,choices.indexOf(button));
  });
}
selectButton('routes',(_,i)=>{
  const name=['新加坡 03','伦敦 04','本机直连'][i];
  document.getElementById('exit').textContent=name;
  document.getElementById('hint').textContent=`系统已切换到${name}，两个固定端口保持原线路。`;
});
selectButton('tabs',b=>{
  const img=document.getElementById('screen');
  const name=b.querySelector('b').textContent;
  img.src=`assets/${b.dataset.image}.png`;img.alt=`PortShunt ${name}界面`;
  document.getElementById('full').href=document.getElementById('zoom').href=img.src;
  document.getElementById('caption').textContent=`${name} · 示例数据`;
});
document.getElementById('copy').onclick=async function(){
  try{await navigator.clipboard.writeText('127.0.0.1:20001');this.textContent='已复制'}
  catch{this.textContent='127.0.0.1:20001'}
  setTimeout(()=>this.textContent='复制示例地址',2500);
};
