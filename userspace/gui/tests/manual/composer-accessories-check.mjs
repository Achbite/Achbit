import assert from 'node:assert/strict';

// Measure the real workbench, including which control receives a pointer at its visible bounds.
const elements = {
  chip: '.conversation-change-dock .conversation-changes-heading', jump: '.local-agent__jump-latest',
  toggle: '.local-agent__composer-disclosure', pet: '.composer-pet__actor', call: '.composer-pet__call-area',
  list: '.conversation-change-dock .conversation-change-list', editor: '.local-agent__composer',
  body: '.local-agent__body', reader: '.local-agent__reader', gear: '.achbit-gui-sidebar-settings',
};
function snapshot(selectors) {
  return Object.fromEntries(Object.entries(selectors).map(([name, selector]) => {
    const el = document.querySelector(selector), r = el?.getBoundingClientRect();
    if (!r?.width || !r.height) return [name, null];
    const x = r.x+r.width/2, y = r.y+r.height/2;
    return [name,{left:r.left, right:r.right, top:r.top, bottom:r.bottom, x,y,
      hit:el.contains(document.elementFromPoint(x,y)), text:el.getAttribute('aria-label') ?? el.innerText.slice(0,28)}];
  }));
}
const intersects = (a,b) => Boolean(a && b && Math.min(a.right,b.right)>Math.max(a.left,b.left) && Math.min(a.bottom,b.bottom)>Math.max(a.top,b.top));
export async function checkComposerAccessories({ navigate, evaluate, until, cmd, frame, record, click, key, type }, baseline = false) {
  const q = selector=>`document.querySelector(${JSON.stringify(selector)})`;
  const boxes=()=>evaluate(`(${snapshot})(${JSON.stringify(elements)})`);
  const metrics=async(width,height)=>{await cmd('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false});await frame();};
  const wheel=async deltaY=>{const {body:b}=await boxes(); await cmd('Input.dispatchMouseEvent',{type:'mouseWheel',x:b.left+65,y:b.top+28,deltaX:0,deltaY});};
  const open=async(mode,pet='feiwan')=>{await navigate('reader-workbench',{changeOverlay:mode,surfaceReview:'1',surfacePet:pet});await until(`${q(elements.chip)}?.textContent.includes('53') && ${q(elements.body)}?.scrollTop>0`);await evaluate('document.fonts.ready.then(()=>true)');await frame();};
  const back=async()=>{await wheel(-560);await until(`${q(elements.jump)}?.getBoundingClientRect().height>0`);await frame();};
  const move=async (x,y)=>{await cmd('Input.dispatchMouseEvent',{type:'mouseMoved',x,y});await frame();};
  await metrics(1440,850); await open('split'); await back();
  const split=await boxes();
  await record('split-history-controls',{chip:split.chip,jump:split.jump,toggle:split.toggle,intersection:intersects(split.chip,split.jump)},!intersects(split.chip,split.jump)&&split.chip.hit&&split.jump.hit&&split.toggle.hit);
  await open('wide'); await until(q('.composer-pet[data-positioned]')); const wide=await boxes();
  await record('ordinary-idle-editor-gap',{gap:wide.editor.top-wide.chip.bottom,chip:wide.chip,pet:wide.pet},wide.editor.top-wide.chip.bottom<=18&&wide.editor.top-wide.chip.bottom>=4);
  if (baseline) {
    const gear=wide.gear; await move(gear.x,gear.y); await evaluate('Promise.all(document.querySelector(".achbit-gui-sidebar-settings").getAnimations().map(a=>a.finished)).then(()=>true)');
    const fill=await evaluate(`getComputedStyle(${q(elements.gear)}).backgroundColor`);
    await record('old-settings-hover',{fill},fill==='rgba(0, 0, 0, 0)'); return;
  }
  const rowOK=s=>{
    const controls=[s.chip,s.jump,s.toggle].filter(Boolean);
    return controls.every((c,i)=>c.hit&&c.bottom<=s.editor.top-3&&c.left>=s.body.left&&c.right<=s.body.right
      && !intersects(c,s.pet)&&controls.slice(i+1).every(other=>!intersects(c,other)));
  };
  const tail=async()=>{await click(elements.jump);await until(`!${q(elements.jump)} && ${q(elements.body)}.hasAttribute('data-following-tail') && Math.abs(${q(elements.body)}.scrollHeight-${q(elements.body)}.clientHeight-${q(elements.body)}.scrollTop)<3`);};
  const vis=s=>`${q(s)}?.getBoundingClientRect().height>0`;
  const input=elements.editor+' > textarea', rail='.achbit-gui-navigation-toggle', full='[data-ui-action="reader.controls.toggle-expanded"]';
  // A draft used to conceal the default-minimized behavior. Start with an empty editor.
  await open('split', 'off');
  await back();
  const splitHit = await evaluate(`(() => {
    const body = ${q(elements.body)}, left = body.getBoundingClientRect().left + 20;
    const arrow = ${q(elements.toggle)}.getBoundingClientRect();
    return body.contains(document.elementFromPoint(left, arrow.top + arrow.height / 2));
  })()`);
  assert.equal(splitHit, false, 'hidden transcript links cannot receive clicks in the disclosure row');
  await tail();
  const minimize = '.local-agent__chat-heading button', launcher = '.local-agent__chat-launcher';
  const chat = '.local-agent__chat-surface--floating:not([inert])';
  const roundTrip = async () => {
    await click(full); await until('!' + q('.local-agent--expanded'));
    await click(full); await until(q('.local-agent--expanded'));
  };
  await click(full); await until(q('.local-agent--expanded'));
  assert.ok(await evaluate('!!' + q(chat)), 'expanding a file preview opens the main chat by default');
  await wheel(-560); await until('!' + q(elements.body) + '.hasAttribute("data-following-tail")');
  const floating = await boxes();
  await record('reader-floating-controls', { bottom: floating.body.bottom, toggle: floating.toggle.top },
    rowOK(floating) && floating.body.bottom <= floating.toggle.top && await evaluate('getComputedStyle(' + q(elements.body) + ').maskImage !== "none"'));
  await cmd('Emulation.setEmulatedMedia', { features: [{ name: 'forced-colors', value: 'active' }] });
  assert.equal(await evaluate(`getComputedStyle(${q(elements.body)}).maskImage`), 'none');
  await cmd('Emulation.setEmulatedMedia', { features: [] });
  await click(elements.toggle);
  await click(minimize); await roundTrip();
  assert.ok(await evaluate(`!!${q(launcher)} && !${q(chat)}`), 'a minimized chat stays minimized through split view');
  await click(launcher);
  assert.ok(await evaluate('document.activeElement === ' + q(input)));
  await roundTrip();
  assert.ok(await evaluate('!!' + q(chat)), 'reopening the chat survives a return through split view');
  assert.equal(await evaluate(q(elements.toggle) + '.getAttribute("aria-expanded")'), 'false');
  await click(elements.toggle);
  await click(input); await key('Escape');
  assert.ok(await evaluate('document.activeElement === ' + q(launcher)));
  await evaluate('window.setSurfacePlan(true)'); await until(q(chat));
  await evaluate('window.setSurfacePlan(false)'); await roundTrip();
  assert.ok(await evaluate('!!' + q(launcher)), 'a new decision reveals the chat without changing the manual preference');
  await click(launcher);
  for(const [name,w,h,mode,pet,expanded,font] of [
    ['wide-off',1440,850,'wide','off',false,1],['split-compact',1280,800,'split','feiwan',false,1],
    ['split-open',1280,800,'split','ahuang',true,1],['narrow-compact',530,760,'split','off',false,1.3],
    ['stacked-open',530,760,'split','feiwan',true,1.3],['small-conversation',390,700,'wide','off',false,1.3],
  ]) {
    await metrics(w,h);await open(mode,pet);
    if(expanded){await click(elements.toggle);await until(q('.composer-pet[data-positioned]'));}
    await evaluate(`document.documentElement.style.setProperty('--ac-ui-font-scale','${font}')`);await frame();
    const rows=[];let sameHeight;
    for(const n of [0,1,25]) {
      await evaluate(`window.setSurfaceFileCount(${n})`);await until(n?`${q(elements.chip)}?.textContent.includes('${n}')`:`!${q(elements.chip)}`);await frame();
      if(!(await boxes()).jump)await back();
      const s=await boxes();sameHeight??=s.editor.top;
      rows.push({n,gap:s.chip?s.editor.top-s.chip.bottom:null,pane:s.body.right-s.body.left,top:s.editor.top,ok:rowOK(s),stable:Math.abs(sameHeight-s.editor.top)<1});
      if(n===25){
        const scroll=await evaluate(q(elements.body)+'.scrollTop');await click(elements.chip);await until(vis(elements.list));await frame();
        const o=await boxes();assert.ok(o.list.left>=s.body.left-1 && o.list.right<=s.body.right+1 && o.list.bottom<=s.chip.top+1 && !intersects(o.list,o.pet),name+': list bounds '+JSON.stringify(o));
        assert.ok(o.jump.hit,name+': the exposed jump remains operable with the list pinned');assert.equal(await evaluate(q(elements.body)+'.scrollTop'),scroll);
      }
      await tail();assert.ok(!(await boxes()).list);const t=await boxes();assert.equal(t.editor.top,s.editor.top);assert.equal(!!t.chip,n>0);
    }
    await record('accessories-'+name,{rows},rows.every(r=>r.ok&&r.stable));
  }
  await metrics(1440,850);await open('split','off');await type(input,'待发草稿 · 不发送');await evaluate(`void(window.rimInput=${q(input)});rimInput.setSelectionRange(1,4,'backward')`);
  await back();await click(rail);await frame();assert.ok(rowOK(await boxes()));await click(rail);await frame();assert.ok(rowOK(await boxes()));
  // Both in-motion measurements above must hold. Click at the settled coordinates.
  await until("document.querySelector('.achbit-gui-workbench').getAnimations().length === 0");
  assert.ok((await boxes()).toggle.hit);
  assert.equal(await evaluate(q(elements.toggle) + ".getAttribute('aria-expanded')"), 'false');
  await click(elements.toggle);await until(`${q(elements.toggle)}.getAttribute('aria-expanded')==='true'`);
  assert.ok(await evaluate(`rimInput===${q(input)}&&rimInput.value==='待发草稿 · 不发送'&&rimInput.selectionStart===1&&rimInput.selectionEnd===4`));
  await evaluate('window.setSurfaceQueue(true)');await until(vis('.local-agent__queued-preview'));const queued=await boxes();
  const queue=await evaluate(`(${snapshot})({q:'.local-agent__queued-preview'})`);assert.ok(queue.q.hit&&!intersects(queue.q,queued.jump)&&!intersects(queue.q,queued.chip));
  await click('.local-agent__queued-preview');await until(vis('dialog[open]'));await key('Escape');await until(`!${q('dialog[open]')}`);await evaluate('window.setSurfaceQueue(false)');
  await click(full);await until(q('.local-agent--expanded'));const exclusive=await boxes();assert.ok(!exclusive.jump&&exclusive.chip?.hit&&exclusive.toggle?.hit);
  await click(elements.chip);await until(vis(elements.list));await key('Escape');await click(full);await until(`!${q('.local-agent--expanded')}`);assert.equal(await evaluate(q(input)+'.value'),'待发草稿 · 不发送');
  await record('queue-rail-and-full-reader',{queue:queue.q,exclusive:{chip:exclusive.chip,toggle:exclusive.toggle,jump:exclusive.jump}},true);
  await evaluate('window.setSurfacePlan(true)');const confirm='[data-ui-action="composer.decision.confirm-plan"]';await until(vis(confirm));if(!(await boxes()).jump)await back();
  const decision=await boxes(),button=await evaluate(`(${snapshot})({confirm:${JSON.stringify(confirm)}})`);assert.ok(rowOK(decision)&&!decision.toggle&&button.confirm.hit);
  await click(elements.chip);await until(vis(elements.list));assert.ok((await boxes()).jump.hit);await tail();await record('decision-retains-independent-actions',{jump:decision.jump,confirm:button.confirm,hasDisclosure:!!decision.toggle},true);
  await open('wide','feiwan');await back();const first=await boxes();const hitAt=async(x,y)=>{for(const [type,extra] of [['mouseMoved',{}],['mousePressed',{button:'left',buttons:1,clickCount:1}],['mouseReleased',{button:'left',clickCount:1}]])await cmd('Input.dispatchMouseEvent',{type,x,y,...extra});await frame();};
  const gaps=[];for(const x of [first.chip.x,first.call.left+2,first.call.right-2]){
    let s=await boxes();await hitAt(x,s.editor.top-9);await until(`Math.abs(${q(elements.pet)}.getBoundingClientRect().x+${q(elements.pet)}.offsetWidth/2-${x})<=3`);s=await boxes();assert.ok(rowOK(s)&&s.pet.hit);gaps.push(s.editor.top-s.chip.bottom);
  }
  await record('pet-local-clearance-and-return',{gaps},gaps[0]>gaps[1]&&gaps[1]===gaps[2]&&gaps[1]<=17);
  await checkSettingsFill({navigate,evaluate,until,frame,click,cmd,key,record});
}

export async function checkSettingsFill({navigate,evaluate,until,frame,click,cmd,key,record}) {
  const gear=elements.gear, close='.achbit-local-agent-settings__close',rail='.achbit-gui-navigation-toggle';
  const q=s=>`document.querySelector(${JSON.stringify(s)})`;
  const move=async(x,y)=>{await cmd('Input.dispatchMouseEvent',{type:'mouseMoved',x,y});await frame();};
  await navigate('send-echo',{scene:'navigation'});await until(q(gear));
  const probe=async()=>{
    await evaluate(`Promise.allSettled(${q(gear)}.getAnimations().map(a=>a.finished)).then(()=>true)`);
    const {data}=await cmd('Page.captureScreenshot',{format:'png'});
    return evaluate(`(async()=>{const b=${q(gear)},r=b.getBoundingClientRect(),img=new Image();img.src='data:image/png;base64,${data}';await img.decode();const c=document.createElement('canvas');c.width=img.width;c.height=img.height;const g=c.getContext('2d');g.drawImage(img,0,0);const x=Math.floor(r.left+18),y=Math.floor(r.top);const pixel=(dx,dy)=>Array.from(g.getImageData(x+dx,y+dy,1,1).data).slice(0,3).join(',');return {inside:pixel(0,6),trailing:pixel(Math.floor(r.width)-36,6),outside:pixel(0,-3),outline:getComputedStyle(b).outlineStyle,focus:b.matches(':focus-visible'),height:r.height}})()`);
  };
  for(const theme of ['light','dark'])for(const folded of [false,true]){
    await evaluate(`document.documentElement.dataset.theme='${theme}'`);
    if(await evaluate(`${q(rail)}.getAttribute('aria-expanded')===${JSON.stringify(String(folded))}`))await click(rail);
    await move(500,40);const idle=await probe();const r=await evaluate(q(gear)+'.getBoundingClientRect().toJSON()');
    await move(r.x+19,r.y+r.height/2);const hoverIcon=await probe();
    await move(r.right-(folded?10:18),r.y+r.height/2);const hoverEnd=await probe();
    await move(500,40);const left=await probe();await click(gear);await until(q(close));await click(close);await until(`!${q(close)}`);await move(500,40);const returned=await probe();
    await evaluate(`${q(gear)}.focus()`);await key('Tab','Tab',8);await key('Tab');await until(`document.activeElement===${q(gear)}`);const keyboard=await probe();
    const contrast=p=>Math.abs(Number(p.inside.split(',')[0])-Number(p.outside.split(',')[0]));
    await record('settings-hover-'+theme+(folded?'-rail':'-full'),{idle,hoverIcon,hoverEnd,left,returned,keyboard},
      [idle,left,returned,keyboard].every(p=>p.inside===p.outside&&p.trailing===p.outside)&&[hoverIcon,hoverEnd].every(p=>contrast(p)>=10&&p.trailing===p.inside)
      &&hoverIcon.inside===hoverEnd.inside&&[idle,hoverIcon,hoverEnd,left,returned,keyboard].every(p=>Math.abs(p.height-38.4)<.05)&&keyboard.focus&&keyboard.outline!=='none');
    await click(gear);await until(q(close));await click(close);await until(`!${q(close)}`);
  }
}
