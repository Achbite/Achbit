import assert from 'node:assert/strict';
export async function checkLiveWindows({navigate, evaluate, until, frame, click, cmd, key, record}) {
  await cmd('Emulation.setDeviceMetricsOverride',{width:1350,height:850,deviceScaleFactor:1,mobile:false});
  await navigate('live-windows');
  const cards='.computer-target-preview__card:not([hidden])';
  try { await until(`document.querySelectorAll('${cards} img').length===3`); }
  catch(error) { console.log('Initial window fixture:', await evaluate(`({body:document.body.innerText,reads:window.windowFixture?.reads(),platform:navigator.platform,hidden:document.hidden,cards:[...document.querySelectorAll('.computer-target-preview__card')].map(n=>[n.dataset.windowKey,n.hidden,n.dataset.folded])})`));throw error; }
  const names=await evaluate(`Array.from(document.querySelectorAll('${cards}'),n=>n.dataset.windowKey)`);
  const selector=(id)=>`.computer-target-preview__card[data-window-key=${JSON.stringify(names.find(v=>v.includes(id)))}]`;
  const a=selector('11]'),b=selector('22]'),p=selector('browser');
  const rect=n=>evaluate(`(()=>{const r=document.querySelector(${JSON.stringify(n)}).getBoundingClientRect();return [r.x,r.y,r.width,r.height]})()`);
  const src=n=>evaluate(`document.querySelector(${JSON.stringify(n+' img')})?.src`);
  const oldA=await src(a),oldB=await src(b);await evaluate(`window.windowFixture.next()`);
  await until(`document.querySelector(${JSON.stringify(a+' img')}).src!==${JSON.stringify(oldA)}&&document.querySelector(${JSON.stringify(b+' img')}).src!==${JSON.stringify(oldB)}`);
  const beforeA=await rect(a),beforeB=await rect(b);const handle=await rect(a+' .computer-target-preview__target');
  const x=handle[0]+handle[2]*.5,y=handle[1]+handle[3]*.5;
  for(const [type,dx,dy,buttons] of [['mouseMoved',0,0,0],['mousePressed',0,0,1],['mouseMoved',-38,30,1],['mouseReleased',-38,30,0]])await cmd('Input.dispatchMouseEvent',{type,x:x+dx,y:y+dy,button:'left',buttons,clickCount:1});
  await frame();const movedA=await rect(a);assert(movedA[0]!==beforeA[0]||movedA[1]!==beforeA[1]);assert.deepEqual(await rect(b),beforeB);assert.deepEqual(await evaluate('window.windowFixture.activations'),[]);
  await click(a+' .computer-target-preview__target');assert.deepEqual(await evaluate('window.windowFixture.activations'),['desk:11:111']);
  await click(b+' .computer-target-preview__close');await until(`document.querySelectorAll('${cards}').length===2`);assert.deepEqual(await rect(a),movedA);
  await click('.computer-preview-returns button');await until(`document.querySelectorAll('${cards}').length===3`);
  await evaluate(`document.querySelector(${JSON.stringify(b+' .computer-target-preview__grip')}).focus()`);await key('Escape');assert.equal(await evaluate(`document.querySelectorAll('${cards}').length`),2);
  await key('Enter');await until(`document.querySelectorAll('${cards}').length===3`);
  await click('#draft');await cmd('Input.insertText',{text:'确认移动的是窗口 A'});await evaluate('document.querySelector("#draft").setSelectionRange(1,3); window.windowFixture.next()');await until(`document.querySelector(${JSON.stringify(a+' img')}).src.includes('%3E5%3C')`);
  const draft=await evaluate(`(()=>{const e=document.querySelector('#draft');return [document.activeElement===e,e.value,e.selectionStart,e.selectionEnd]})()`);assert.deepEqual(draft,[true,'确认移动的是窗口 A',1,3]);
  await click('#reader');await frame();const reader=await rect('#actual-reader'),footer=await rect('.local-agent__composer-shell');
  for(const c of [a,b,p]){const r=await rect(c);assert(r[0]+r[2]<=reader[0]+1&&r[1]+r[3]<=footer[1]+1);}
  await click('#full');await until(`document.querySelector('.computer-target-preview').hidden`);await click('#full');await click('#reader');await until(`document.querySelector(${JSON.stringify(a+' img')})`);assert.deepEqual(await rect(a),movedA);
  await evaluate('window.windowFixture.closeB()');await until(`document.querySelectorAll('${cards}').length===2`);assert.equal(await evaluate(`document.querySelector(${JSON.stringify(b)})`),null);
  await record('independent-live-window-controls',{targets:names,firstMoved:[beforeA,movedA],unaffected:beforeB,draft,activations:await evaluate('window.windowFixture.activations')},true);
  await evaluate('window.windowFixture.settle()');await until(`!document.querySelector('.computer-target-preview')`);const reads=await evaluate('window.windowFixture.reads()');await evaluate('new Promise(r=>setTimeout(r,650))');assert.equal(await evaluate('window.windowFixture.reads()'),reads);
}
