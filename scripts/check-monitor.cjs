'use strict';
const assert=require('node:assert/strict');
// 使用隔离的示例后端操作，既验证请求范围，也确保断开按钮不会误操作相邻连接。
module.exports=async page=>{
  const radio=name=>page.getByRole('radio',{name,exact:true});
  await radio('固定端口').click();
  await page.locator('#historyRows').getByText('20001',{exact:true}).waitFor({timeout:3000});
  assert.equal(await page.locator('#historyScope').isDisabled(),true);
  for(const [name,text] of [['订阅','个人网络'],['节点','香港 01 · 个人网络'],['应用','Safari']]){
    await radio(name).click();
    await page.locator('#historyRows').getByText(text,{exact:true}).waitFor({timeout:3000});
  }
  assert.equal(await page.locator('#historyScope').inputValue(),'all');
  await radio('本月').click();
  await page.locator('.daily-series>div').nth(17).waitFor({timeout:3000});
  await page.locator('#pauseHistory').click();
  await page.getByRole('button',{name:'继续记录'}).click({timeout:3000});
  await page.locator('[data-view=connections]').click();
  // 等待首个真实快照，避免网络响应稍慢时把空列表当作筛选结果。
  await page.locator('.live-row').first().waitFor({timeout:4000});
  await page.locator('#protocolFilter').selectOption('UDP');
  assert.equal(await page.locator('.live-row').count(),1);
  await page.locator('#protocolFilter').selectOption('');
  await page.locator('#connectionFilter').fill('mail');
  assert.equal(await page.locator('.live-row').count(),1);
  await page.locator('.live-row').click();
  assert.match(await page.locator('#detailBody').innerText(),/office.example/);
  await page.keyboard.press('Escape');
  await page.locator('#connectionFilter').fill('');
  await page.locator('#showFailures').click();
  assert.match(await page.locator('#detailBody').innerText(),/连接超时/);
  await page.locator('#dismissDetail').click();
  await radio('多端口代理').click();
  await page.locator('.live-row').first().getByText('固定端口 :20001').waitFor({timeout:4000});
  const requests=[];
  const record=r=>{if(r.url().endsWith('/api/monitor'))requests.push(r.postDataJSON())};
  // 移动鼠标期间计时器仍允许正常轮询。界面确认悬停后再统计，避免误算上一次请求。
  await page.locator('.live-row').first().hover();
  await page.locator('#liveStatus').filter({hasText:'悬停中'}).waitFor({timeout:3000});
  page.on('request',record);
  try{
    await page.evaluate(()=>pollConnections());
    assert.equal(requests.filter(r=>r.action==='list').length,0);
    await page.locator('[data-cut="connection-2"]').click();
    await page.locator('[data-cut="connection-2"]').waitFor({state:'hidden',timeout:3000});
    assert.deepEqual(requests.filter(r=>r.action==='close'),[{scope:'ports',action:'close',id:'connection-2'}]);
  }finally{page.off('request',record);}
};
