import assert from 'node:assert/strict';

// The toolbar stays in the tab order while fading out. Only the design tweak uses visibility.
export function previewToolbarState(root, shown) {
  return `(() => {
    const style = getComputedStyle(document.querySelector('${root} .interactive-preview__controls'));
    return ${shown ? "style.opacity === '1' && style.pointerEvents === 'auto' && style.visibility === 'visible'"
      : "style.opacity === '0' && style.pointerEvents === 'none'"};
  })()`;
}

/** Shipped conversation and Reader; fixture transport archives HTML and captures the real PNG. */
export async function checkPreviewDesign({navigate, evaluate, cmd, until, frame, frameContent, moveTo, click, key, record}) {
  const card = '.interactive-preview--inline', sidebar = '.reader-pane:not([hidden]) .interactive-preview--reader';
  const part = (id, root=card) => `${root} [data-ui-part="${id}"]`;
  const child = (expr,root=card) => frameContent(`${root} iframe`,expr);
  const state = root => child(`(()=>({heading:document.querySelector('#heading').textContent,summary:document.querySelector('#summary').textContent,labels:!document.querySelector('#role').hidden,color:getComputedStyle(document.querySelector('#bubble')).borderLeftColor,standalone:!document.querySelector('#standalone').hidden}))()`,root);
  const settle = async (predicate,root=card) => { let actual; for (let i=0;i<30;i++) {actual=await state(root);if(predicate(actual))return actual;await frame();} assert.fail('Canvas did not settle: '+JSON.stringify(actual)); };
  // Ready is a document fact, not the end of its initial fit or a Reader split transition.
  const stableHit = async selector => {
    const hit=await evaluate(`(async()=>{const e=document.querySelector(${JSON.stringify(selector)});e.scrollIntoView({block:'nearest'});let last='',stable=0,result={};for(let i=0;i<90;i++){await new Promise(requestAnimationFrame);const r=e.getBoundingClientRect(),bounds=r.toJSON(),sig=JSON.stringify(bounds),target=document.elementFromPoint(r.x+r.width/2,r.y+r.height/2);stable=sig===last?stable+1:0;last=sig;result={bounds,hit:e.contains(target),target:target?.outerHTML.slice(0,200)};if(stable>5&&result.hit)return result;}return result})()`);
    assert.ok(hit.hit,`not hittable ${selector}: `+JSON.stringify(hit));
  };
  const inside = async selector => {
    const sel = `${card} iframe`;
    await stableHit(sel);
    const offset = await child(`(()=>{const r=document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2,innerWidth]})()`);
    const pos=await evaluate(`(()=>{const f=document.querySelector('${sel}'),r=f.getBoundingClientRect(),x=r.left+${offset[0]}*r.width/${offset[2]},y=r.top+${offset[1]}*r.width/${offset[2]};return {x,y,hit:document.elementFromPoint(x,y)===f}})()`);
    assert(pos.hit,JSON.stringify(pos));for(const type of ['mousePressed','mouseReleased']) await cmd('Input.dispatchMouseEvent',{type,x:pos.x,y:pos.y,button:'left',clickCount:1});await frame();
  };
  const disabled = sel => evaluate(`document.querySelector(${JSON.stringify(sel)}).disabled`);
  const openMore = async () => {
    const trigger = part('more');
    if (await evaluate(`document.querySelector('${trigger}').getAttribute('aria-expanded')==='true'`)) return;
    // A longer source can leave the toolbar above the visible transcript. A wheel gesture detaches tail following.
    const scroll = await evaluate(`(() => {
      const button = document.querySelector('${trigger}'), body = button.closest('.local-agent__body').getBoundingClientRect();
      const top = button.getBoundingClientRect().top;
      return top < body.top ? { x: body.right - 24, y: body.top + body.height / 3, deltaY: top - body.top - 120 } : null;
    })()`);
    if (scroll) {
      await cmd('Input.dispatchMouseEvent', { type: 'mouseWheel', deltaX: 0, ...scroll });
      await frame();
    }
    // Switching back from source can leave the pointer outside the hover toolbar.
    await moveTo(trigger);
    await stableHit(trigger);
    await click(trigger);
    await until(`document.querySelector('${trigger}').getAttribute('aria-expanded')==='true'`);
  };
  const takePng = async n => {await openMore();await click(part('save'));await until(`window.readerWorkbench.designImages.length===${n}`);};
  await cmd('Emulation.setDeviceMetricsOverride',{width:1380,height:850,deviceScaleFactor:1,mobile:false});
  await cmd('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 2, y: 2 });
  await navigate('reader-workbench',{artifactOpening:'design'});
  await until(`document.querySelector('${part('contents')}')`);
  await settle(s=>s.heading==='系统指令' && !s.standalone);
  assert(await disabled(part('previous')));assert(!await disabled(part('next')));
  const visibility = part => `getComputedStyle(document.querySelector('${card} ${part}')).visibility`;
  const tweak = visibility('.preview-design__tweak');
  const header = shown => previewToolbarState(card, shown);
  const idle = await evaluate(`({headerHidden:${header(false)}, tweak:${tweak}, navigation:${visibility('.preview-design__nav')},
    background:getComputedStyle(document.querySelector('${card} .preview-design')).backgroundColor})`);
  await record('design-idle', idle, idle.headerHidden && idle.tweak === 'hidden'
    && idle.navigation === 'visible' && idle.background === 'rgba(0, 0, 0, 0)');
  const position = await evaluate(`document.querySelector('${card} iframe').getBoundingClientRect().toJSON()`);
  await cmd('Input.dispatchMouseEvent', { type: 'mouseMoved', x: position.x + 16, y: position.y + 16 });
  await until(`${header(true)} && ${tweak} === 'visible'`);
  assert(await evaluate(`!document.querySelector('.local-agent__reader:not([hidden])') && getComputedStyle(document.querySelector('${card} .interactive-preview__controls')).visibility==='visible'`));
  const toolbar = await evaluate(`(() => {
    const preview = document.querySelector('${card}');
    const bounds = selector => preview.querySelector(selector).getBoundingClientRect().toJSON();
    return { title: bounds('.interactive-preview__name'), more: bounds('[data-ui-part="more"]'),
      expand: bounds('[data-ui-part="open-reader"]'), frame: bounds('iframe'),
      border: getComputedStyle(preview.querySelector('.interactive-preview__body')).borderTopWidth };
  })()`);
  assert.equal(toolbar.border, '0px');
  assert.deepEqual(toolbar.frame, position, 'revealing the header and adjustments must not move the frame');
  assert.ok(toolbar.expand.width > 0 && toolbar.more.right <= toolbar.expand.left && toolbar.title.right <= toolbar.more.left);
  assert.ok(toolbar.expand.bottom <= toolbar.frame.top && toolbar.expand.right <= toolbar.frame.right + 1);
  assert.ok(Math.abs(toolbar.more.top - toolbar.expand.top) < 1, 'preview actions should share one row');
  await evaluate(`void(window.designFrame=document.querySelector('${card} iframe'))`);
  await record('design-inline-first',{ready:true,scene:'1/5'},true);
  await evaluate(`document.querySelector('${part('next')}').focus()`);await key('Enter');
  await settle(s=>s.heading==='用户输入'); assert(await evaluate(`document.activeElement.matches('${part('next')}')`));
  await click(part('contents'));await click(`${card} .preview-design__contents button:last-child`);
  await settle(s=>s.heading==='回到下一轮');assert(await disabled(part('next')));
  await click(part('previous'));await settle(s=>s.heading==='生成回复');
  await takePng(1);
  await click(part('tweaks'));await click(`${part('choose')}[aria-pressed="false"]`);await click(`${card} input[role=switch]`);
  // Native range keyboard input and a DOM input/change for the OS-owned color picker.
  const range = `${card} input[type=range]`;await evaluate(`document.querySelector('${range}').focus()`);
  for(const type of ['keyDown','keyUp']) await cmd('Input.dispatchKeyEvent',{type,key:'ArrowRight',code:'ArrowRight',windowsVirtualKeyCode:39});
  await evaluate(`(()=>{const e=[...document.querySelectorAll('${card} input[type=color]')].at(-1);Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,'#ec3410');e.dispatchEvent(new Event('input',{bubbles:true}));e.dispatchEvent(new Event('change',{bubbles:true}));})()`);
  const adjusted=await settle(s=>s.summary==='Lite · 4 轮对话'&&!s.labels&&s.color==='rgb(236, 52, 16)');
  await record('design-adjustments-open',adjusted,true);
  await key('Escape');await until(`!document.querySelector('${card} .preview-design__panel')`);
  assert(await evaluate(`document.activeElement.matches('${part('tweaks')}')`));
  await takePng(2);
  const png=await evaluate(`(async()=>{const stats=[];for(const blob of window.readerWorkbench.designImages){const im=await createImageBitmap(blob),can=document.createElement('canvas');can.width=im.width;can.height=im.height;const ctx=can.getContext('2d');ctx.drawImage(im,0,0);const d=ctx.getImageData(0,0,im.width,im.height).data;let accent=0;for(let i=0;i<d.length;i+=4)if(d[i]===236&&d[i+1]===52&&d[i+2]===16)accent++;stats.push({width:im.width,height:im.height,accent});im.close()}return stats})()`);
  assert.equal(png[0].accent,0);assert(png[1].accent>30,JSON.stringify(png));
  const canvas=await child('[document.body.scrollWidth,document.body.scrollHeight]');assert.deepEqual([png[1].width,png[1].height],canvas.map(x=>x*2));
  await openMore();await click(part('toggle-source'));await until(`document.querySelector('${card}[data-show-source]')`);
  await openMore();await click(part('toggle-source'));await until(`!document.querySelector('${card}[data-show-source]')`);
  await settle(s=>s.summary===adjusted.summary&&s.heading===adjusted.heading);
  await openMore();await click(part('open-reader'));await until(`document.querySelector('${part('tweaks',sidebar)}')`);
  const secondary=await settle(s=>s.heading==='系统指令'&&s.summary==='Plus · 3 轮对话'&&!s.standalone,sidebar);
  assert(await evaluate(`document.querySelector('${card} iframe')===window.designFrame && window.artifactOpening.reads.length===2`));
  assert.deepEqual(await state(),adjusted);
  await stableHit(part('tweaks'));
  await click(part('tweaks'));await until(`document.querySelector('${part('reset-tweaks')}')`);await click(part('reset-tweaks'));const reset=await settle(s=>s.heading==='生成回复'&&s.labels&&s.summary==='Plus · 3 轮对话'&&s.color!=='rgb(236, 52, 16)');
  await record('design-export-and-independent-reader',{png,secondary,reset},true);
  await navigate('preview-layout',{inline:'scenes'});await until(`document.querySelector('${part('tweaks')}')`);
  await evaluate('window.previewLayout.configure(310,18,1.25)');await frame();
  await click('#outside');
  await until(`${header(false)} && ${tweak} === 'hidden'`);
  await key('Tab');
  await until(`${header(true)} && ${tweak} === 'visible'`);
  // Initial fitting can still move the dock after zoom changes.
  await stableHit(part('tweaks'));await click(part('tweaks'));
  await until(`document.querySelector('${part('reset-tweaks')}')`);
  const narrow=await evaluate(`(()=>{const card=document.querySelector('${card}'),b=card.getBoundingClientRect(),p=card.querySelector('.preview-design__panel').getBoundingClientRect(),f=card.querySelector('iframe').getBoundingClientRect(),nav=card.querySelector('.preview-design__nav').getBoundingClientRect(),t=card.querySelector('.preview-design__tweak').getBoundingClientRect();return {fits:p.left>=b.left-1&&p.right<=b.right+1,clear:f.bottom<=nav.top+1&&nav.right<=t.left+1,scrollable:p.height>0,oneRead:window.previewLayout.reads('scenes')===1}})()`);
  assert(Object.values(narrow).every(Boolean),JSON.stringify(narrow));await record('design-narrow-panel',narrow,true);
  await click('#outside');assert(!await evaluate(`document.querySelector('${card} .preview-design__panel')!==null`));
  await navigate('preview-layout',{inline:'comparison'});await until(`document.querySelector('${part('scene')}')`);
  const second = `${part('scene')}:last-child`;
  await stableHit(second);await click(second);await until(`document.querySelector('${second}').getAttribute('aria-pressed')==='true'`);await frame();assert.deepEqual(await child(`[...document.querySelectorAll('[data-achbit-page]')].map(p=>p.hidden)`),[true,false]);
  assert(!await evaluate(`!!document.querySelector('${part('tweaks')},${part('contents')}')`));
  await navigate('preview-layout',{inline:'invalid'});await until(`document.querySelector('${card}')?.dataset.previewReady==='true'`);
  assert(!await evaluate(`!!document.querySelector('${card} .preview-design')`));await inside('button');assert.equal(await child('document.querySelector("button").textContent'),'42');
  await record('design-optional-contract',{segments:true,invalidStillInteractive:true},true);
  await navigate('preview-layout',{inline:'localForm'});
  await until(`document.querySelector('${card}')?.dataset.previewReady==='true'`);
  assert.equal(await evaluate(`document.querySelector('${card} iframe').sandbox.value`),'allow-scripts');
  await inside('#answer span');
  const submissions = () => child('document.querySelector("output").textContent');
  assert.equal(await submissions(),'');
  await child('document.querySelector("input").value="yes"');
  await inside('#answer span');
  await inside('#enter');
  assert.equal(await submissions(),'answer enter ');
  await inside('#skip');
  await inside('#external');
  assert.equal(await submissions(),'answer enter ');
  await record('design-local-form',{submissions:await submissions()},true);
}
