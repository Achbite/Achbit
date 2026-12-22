import assert from 'node:assert/strict';

// Image and glyph open their own exact target; the sibling close control hides only that preview.
export async function checkLiveWindows({navigate,evaluate,until,frame,click,cmd,key,record},baseline=false) {
  const metrics=async(w,h)=>{await cmd('Emulation.setDeviceMetricsOverride',{width:w,height:h,deviceScaleFactor:1,mobile:false});await frame();};
  const q=s=>`document.querySelector(${JSON.stringify(s)})`, cards='.computer-target-preview__card:not([hidden])', action=' .computer-target-preview__open',image=' .computer-target-preview__target',close=' .computer-target-preview__close';
  const rect=s=>evaluate(q(s)+'.getBoundingClientRect().toJSON()');
  const pointer=(type,x,y,button='none',buttons=0)=>cmd('Input.dispatchMouseEvent',{type,x,y,button,buttons,clickCount:1});
  const at=async(x,y,button='left')=>{await pointer('mouseMoved',x,y);await pointer('mousePressed',x,y,button,button==='left'?1:2);await pointer('mouseReleased',x,y,button);await frame();};
  const roster=n=>until(`document.querySelectorAll('${cards} img').length===${n}`);
  const log=()=>evaluate('window.windowFixture.activations');
  await metrics(1350,850);await navigate('live-windows', {platform:process.argv.includes('--windows')?'Win32':'MacIntel'});await roster(3);
  const names=await evaluate(`Array.from(document.querySelectorAll('${cards}'),n=>n.dataset.windowKey)`);
  const card=id=>`.computer-target-preview__card[data-window-key=${JSON.stringify(names.find(n=>n.includes(id)))}]`;
  const A=card('11]'),B=card('22]'),P=card('browser');
  const shown=()=>evaluate(`Array.from(document.querySelectorAll('${cards} ${action.trim()}')).filter(b=>getComputedStyle(b).opacity==='1'&&b.getBoundingClientRect().width).map(b=>b.closest('[data-window-key]').dataset.windowKey)`);
  const exposed=async s=>{
    const pt=await evaluate(`(()=>{const e=${q(s)},r=e.getBoundingClientRect();for(let y=r.top+5;y<r.bottom-2;y+=4)for(let x=r.left+6;x<r.right-2;x+=6){const n=document.elementFromPoint(x,y);if(e.contains(n)&&!n?.closest('.computer-target-preview__close,details') && (!n?.closest('button') || n.closest('.computer-target-preview__target')))return {x,y};}return null})()`);
    assert.ok(pt,`exposed picture: ${s}`);return pt;
  };
  const engage=async s=>{const {x,y}=await exposed(s);await pointer('mouseMoved',x,y);await frame();assert.deepEqual(await shown(),[await evaluate(q(s)+'.dataset.windowKey')]);};
  const beforeA=await rect(A),beforeB=await rect(B),beforeP=await rect(P);
  const chrome=await evaluate(`Array.from(document.querySelectorAll('${cards}'),e=>{const r=e.getBoundingClientRect(),i=e.querySelector('img').getBoundingClientRect();return {border:getComputedStyle(e).borderTopWidth,bar:!!e.querySelector('.computer-target-preview__bar')?.getClientRects().length,edges:[r.left-i.left,r.top-i.top,r.right-i.right,r.bottom-i.bottom]}})`);
  const diagonal=(first,second)=>second.x>first.x && second.x<first.right && second.y>first.y && second.y<first.bottom;
  const clean=chrome.every(c=>!c.bar&&c.border==='0px'&&c.edges.every(n=>Math.abs(n)<1));
  await record('borderless-live-stack',{boxes:[beforeA,beforeB,beforeP],chrome,idle:await shown()},clean&&diagonal(beforeA,beforeB)&&diagonal(beforeB,beforeP)&&!(await shown()).length);
  if(baseline)return;
  // The Host double publishes a real remaining lifetime; the production poller and renderer own display and expiry.
  await engage(A);
  const dot=A+' .computer-target-preview__pointer';
  await evaluate('window.windowFixture.point(.25,.65)');await until(q(dot));
  const sample=await evaluate(`(()=>{const p=${q(dot)},r=p.getBoundingClientRect(),img=${q(A+' img')}.getBoundingClientRect(),cx=r.x+r.width/2,cy=r.y+r.height/2;return {error:[cx-img.x-img.width*.25,cy-img.y-img.height*.65],size:r.width,hit:document.elementFromPoint(cx,cy)?.closest('button')===${q(A+image)},active:document.querySelectorAll('.computer-target-preview__pointer').length,animations:p.getAnimations().length}})()`);
  assert.ok(sample.error.every(n=>Math.abs(n)<=1));assert.ok(sample.hit);assert.equal(sample.active,1);assert.equal(sample.size,8);assert.equal(sample.animations,0);
  await record('native-action-position-on-thumbnail',sample,true);
  await evaluate('window.windowFixture.point(.75,.65)');await until(`${q(dot)}?.style.left==='75%'`);
  const light=await rect(dot);await record('native-action-position-on-light-thumbnail',{center:[light.x+light.width/2,light.y+light.height/2]},true);
  // Stall the next poll across expiry. The point must disappear even without a reply, and the late sample stays hidden.
  const held=await evaluate('window.windowFixture.hold();window.windowFixture.reads()');
  await until(`window.windowFixture.reads()>${held}`);await until(`!${q(dot)}`);
  assert.equal(await evaluate('window.windowFixture.reads()'),held+1,'expiry must not wait for a poll to return');
  await evaluate('window.windowFixture.release()');await frame();assert.equal(await evaluate(`!!${q(dot)}`),false,'late sample cannot reintroduce its point');
  await evaluate('window.windowFixture.point(0,.5)');await until(q(dot));
  const edge=await rect(dot),pic=await rect(A+' img');assert.ok(Math.abs(edge.x+edge.width/2-pic.x)<=1,'clip the shape, preserve the edge coordinate');
  await evaluate('window.windowFixture.point(-.01,.5)');await until(`!${q(dot)}`);
  // Conceal and restore while a still-fresh sample is in flight. Its old visibility generation must be discarded.
  const beforeHide=await evaluate('window.windowFixture.point(.1,.4);window.windowFixture.hold();window.windowFixture.reads()');
  await until(`window.windowFixture.reads()>${beforeHide}`);await click('#settings');await click('#settings');
  await evaluate('window.windowFixture.clearPoint();window.windowFixture.release()');await frame();assert.equal(await evaluate(`!!${q(dot)}`),false);
  assert.deepEqual(await log(),[]);await record('native-point-expires-without-input',{edgeCenter:edge.x+edge.width/2,imageLeft:pic.x,activations:await log()},true);
  // Use separate, non-cancelling keystrokes: neither plain arrows nor Shift+arrows position a window.
  await evaluate(q(A+image)+'.focus()');const hint=await evaluate(q(A+image)+`.getAttribute('title')`);
  await key('ArrowLeft');const afterArrow=await rect(A);await key('ArrowDown','ArrowDown',8);const afterShift=await rect(A);
  const keyboardIdle=!hint&&afterArrow.x===beforeA.x&&afterArrow.y===beforeA.y&&afterShift.x===beforeA.x&&afterShift.y===beforeA.y&&!(await log()).length;
  await record('picture-without-move-tooltip-or-arrow-shortcuts',{hint,before:beforeA,afterArrow,afterShift},keyboardIdle);
  assert.ok(keyboardIdle,'no native movement tooltip or arrow movement on the picture');
  for(const s of [A,B,P])assert.ok(await exposed(s));
  const source=s=>evaluate(q(s+' img')+'.src');const oldA=await source(A),oldB=await source(B);await evaluate('window.windowFixture.next()');
  await until(`${q(A+' img')}.src!==${JSON.stringify(oldA)} && ${q(B+' img')}.src!==${JSON.stringify(oldB)}`);
  await engage(A);assert.deepEqual(await log(),[]);const badge=await rect(A+action);
  assert.ok(badge.left>=beforeA.left && badge.left<beforeA.left+12 && badge.top>=beforeA.top && badge.top<beforeA.top+12 && badge.width>=24 && badge.width<=30);
  const face={x:beforeA.x+beforeA.width/2,y:beforeA.y+beforeA.height*.7};await at(face.x,face.y);const openedImage=await log();
  const hasClose=await evaluate(`!!${q(A+close)}`);await record('picture-first-click-and-own-close',{openedImage,hasClose},openedImage.length===1&&openedImage[0]==='desk:11:111'&&hasClose);
  assert.deepEqual(openedImage,['desk:11:111']);assert.ok(hasClose);
  const closeBox=await rect(A+close);assert.ok(closeBox.left>badge.right&&closeBox.right<=beforeA.right&&closeBox.top>=beforeA.top);
  // Drag across the edge of the rail into the conversation. No neighboring window or native focus moves.
  const xy=await exposed(A);await pointer('mousePressed',xy.x,xy.y,'left',1);await pointer('mouseMoved',xy.x-50,xy.y+55,'left',1);await pointer('mouseReleased',xy.x-50,xy.y+55,'left');await frame();
  const movedA=await rect(A);assert.notDeepEqual(movedA,beforeA);assert.deepEqual(await rect(B),beforeB);assert.deepEqual(await log(),openedImage);
  for(const [s,id] of [[A,'desk:11:111'],[B,'desk:22:122'],[P,'browser:p']]){await engage(s);await click(s+action);assert.equal((await log()).at(-1),id);}
  assert.deepEqual(await log(),[...openedImage,'desk:11:111','desk:22:122','browser:p']);
  await engage(B);const existing=await log(),exactB=await rect(B);await at(exactB.x+exactB.width/2,exactB.y+exactB.height*.7);assert.deepEqual(await log(),[...existing,'desk:22:122']);
  const beforeClose=await log();await click(B+close);await roster(2);assert.deepEqual(await log(),beforeClose);assert.deepEqual(await rect(A),movedA);
  await click('.computer-preview-returns button');await roster(3);await until(`document.activeElement===${q(B+image)}`);
  await key('Tab');await until(`document.activeElement===${q(B+close)}`);await key(' ');await roster(2);assert.deepEqual(await log(),beforeClose);
  await key('Enter');await roster(3);await record('independent-pointer-and-keyboard-close',{before:beforeClose,after:await log(),other:await rect(A),restored:await rect(B)},true);
  await record('exact-same-title-window-actions',{names,firstMoved:[beforeA,movedA],unaffected:beforeB,activations:await log()},true);
  await engage(B);const menuPoint=await exposed(B);await at(menuPoint.x,menuPoint.y,'right');await until(q('[role=menu]'));await click('[role=menu] [role=menuitem]:first-child');
  await until(`${q(B)}.dataset.folded==='true'`);
  const grip=B+' .computer-target-preview__grip', header=await rect(grip), foldedAt=await rect(B), handleInfo=await evaluate(`(()=>{const e=${q(grip)};return {hint:e.getAttribute('title'),tabIndex:e.tabIndex,label:e.innerText}})()`), logAtFold=await log();
  const gx=header.x+header.width/2,gy=header.y+header.height/2;await pointer('mouseMoved',gx,gy);await pointer('mousePressed',gx,gy,'left',1);await pointer('mouseMoved',gx-12,gy+18,'left',1);await pointer('mouseReleased',gx-12,gy+18,'left');await frame();
  const foldedMoved=await rect(B);await record('folded-header-still-draggable',{handleInfo,foldedAt,foldedMoved},handleInfo.hint===null&&handleInfo.tabIndex<0&&!!handleInfo.label&&(foldedMoved.x!==foldedAt.x||foldedMoved.y!==foldedAt.y));
  assert.deepEqual(await rect(A),movedA);assert.deepEqual(await log(),logAtFold);
  await click(B+' .computer-target-preview__fold');await roster(3);
  await evaluate(q(B+image)+'.focus()');await key('Escape');await roster(2);assert.deepEqual(await rect(A),movedA);
  await key('Enter');await roster(3);await until(`document.activeElement===${q(B+image)}`);
  const prior=await log();await key('Enter');assert.deepEqual(await log(),[...prior,'desk:22:122']);
  await click('#draft');await cmd('Input.insertText',{text:'确认移动的是窗口 A'});await evaluate('document.querySelector("#draft").setSelectionRange(1,3);window.windowFixture.next()');await until(`${q(A+' img')}.src.includes('%3E5%3C')`);
  const draft=await evaluate(`(()=>{const e=${q('#draft')};return [document.activeElement===e,e.value,e.selectionStart,e.selectionEnd]})()`);assert.deepEqual(draft,[true,'确认移动的是窗口 A',1,3]);
  await evaluate('window.windowFixture.page(false)');await roster(2);await evaluate('window.windowFixture.page(true);window.windowFixture.portrait()');await roster(3);
  await until(`Math.abs(${q(P+' img')}.getBoundingClientRect().width/${q(P+' img')}.getBoundingClientRect().height-390/930)<.02`);
  await click('#reader');await frame();
  for(const w of [1350,730,540]){await metrics(w,760);const r=await rect('#actual-reader'),f=await rect('.local-agent__composer-shell');for(const s of [A,B,P]){const b=await rect(s);assert.ok(b.width>0&&b.right<=r.left+1&&b.bottom<=f.top+1);}}
  await click('#full');await until(`${q('.computer-target-preview')}.hidden`);await click('#full');await click('#settings');await until(`${q('.computer-target-preview')}.hidden`);await click('#settings');await metrics(1350,850);await click('#reader');await roster(3);assert.deepEqual(await rect(A),movedA);
  await engage(P);const portraitOpen=await rect(P+action),portraitClose=await rect(P+close);assert.ok(portraitOpen.right<=portraitClose.left);
  const page=await rect(P);const beforePage=await log();await at(page.x+page.width/2,page.y+page.height*.7);assert.deepEqual(await log(),[...beforePage,'browser:p']);
  await evaluate('window.windowFixture.timeout()');
  await at(page.x+page.width/2,page.y+page.height*.7);
  await until(`${q(P+' details')}?.textContent.includes('surfaceNotMounted')`);
  const portrait = await rect(P+' img'), detail = await rect(P+' details'), summary = await rect(P+' summary');
  assert.ok(Math.abs(portrait.left-page.left)<1 && Math.abs(portrait.width-page.width)<1 && Math.abs(portrait.height-page.height)<1);
  assert.ok(detail.width >= 200 && summary.height < 48, JSON.stringify({portrait,detail,summary}));
  await click(P+' summary');await until(`${q(P+' details')}.open`);
  await evaluate('window.windowFixture.ack(36)');await evaluate('new Promise(r=>setTimeout(r,500))');
  assert.ok(await evaluate(`!!${q(P+' details')}`));
  await record('portrait-error-independent-width',{portrait,detail,summary},true);
  await evaluate('window.windowFixture.ack(37)');await until(`!${q(P+' details')}`);
  assert.deepEqual(await rect(P), page);
  await evaluate('window.windowFixture.reject(true)');await engage(A);const count=(await log()).length;await click(A+action);await until(`${q(A+' details')}?.textContent.includes('window_generation_changed')`);assert.equal((await log()).length,count+1);
  assert.equal((await log()).at(-1),'desk:11:111','no activation fallback to the other same-title window');
  await evaluate('window.windowFixture.closeB()');await roster(2);assert.equal(await evaluate(`!!${q(B)}`),false);
  await record('stack-recovery-and-boundaries',{draft,portrait:await rect(P+' img'),error:await evaluate(q(A+' details')+'.textContent'),activations:await log()},true);
  await evaluate('window.windowFixture.settle()');await until(`!${q('.computer-target-preview')}`);const reads=await evaluate('window.windowFixture.reads()');await evaluate('new Promise(r=>setTimeout(r,650))');assert.equal(await evaluate('window.windowFixture.reads()'),reads);
  await checkReaderActivation({ navigate, evaluate, until, frame, record, cmd });
}

// Exercise the mounted Reader and its real layout effects. Only the native bridge is a fixture.
async function checkReaderActivation({ navigate, evaluate, until, frame, record, cmd }) {
  function installBridge() {
    const listeners = new Map(), layouts = [];
    const binding = { hostInstanceId:'fixture', windowLabel:'main' };
    const page = { ...binding, sessionId:'session:reader-workbench', previewId:'page:test', kind:'page',
      url:'https://reader.test/', status:'ready', navigation:{title:'Browser'}, visible:false,
      viewport:{mode:'adaptive'}, zoom:1, surface:{ generation:5, sequence:0, activationId:1, activationAck:0, reason:'inactive' } };
    const send = (name, payload) => listeners.get(name)?.forEach(fn => fn({payload}));
    window.testReader = { layouts, activate(id, sessionId = page.sessionId) {
      send('achbit:browser-activate', { ...page, sessionId, surface:{ ...page.surface, activationId:id } });
      // A previously queued navigation snapshot can arrive before the next animation frame.
      send('achbit:browser-page', structuredClone(page));
    } };
    window.__TAURI__ = {
      event: { async listen(name, fn) {
        if (!listeners.has(name)) listeners.set(name, new Set());
        const set = listeners.get(name); set.add(fn); return () => set.delete(fn);
      } },
      core: { async invoke(command, args) {
        if (command === 'achbit_browser_host') return {...binding};
        if (command !== 'achbit_browser_command') return;
        const {input} = args;
        if (input.action === 'list') return {pages:[structuredClone(page)]};
        if (input.action === 'layout' || input.action === 'activationResult') layouts.push(input);
        return structuredClone(page);
      } },
    };
  }
  const {identifier} = await cmd('Page.addScriptToEvaluateOnNewDocument', {source:`(${installBridge.toString()})()`});
  try {
    await navigate('reader-workbench', {language:'en-US'});
    await until(`testReader.layouts.some(l=>l.reason==='inactive')`);
    for (const id of [41,42]) {
      await evaluate(`testReader.activate(${id})`);
      await until(`testReader.layouts.some(l=>l.visible && l.previewId==='page:test' && l.activationId===${id} && l.surfaceGeneration===5)`);
      await frame();
    }
    await evaluate(`testReader.activate(43,'session:unselected')`);
    await until(`testReader.layouts.some(l=>l.reason==='sessionNotSelected' && l.activationId===43)`);
    const layouts = await evaluate('testReader.layouts');
    assert.ok(!layouts.some(l=>l.visible && l.activationId===43));
    assert.equal(layouts.filter(l=>l.visible).at(-1).activationId,42);
    await record('reader-receives-inactive-activation', layouts, true);
  } finally { await cmd('Page.removeScriptToEvaluateOnNewDocument',{identifier}); }
}
