import assert from 'node:assert/strict';

// Unlike a wheel over a DOM child, an iframe's wheel never bubbles to the reader.
export async function checkPlayingPreview({ navigate, evaluate, cmd, until, frame, frameContent, record }) {
  const selector = '.interactive-preview--inline iframe';
  const child = expression => frameContent(selector, expression);
  const read = async () => {
    const pane = await evaluate(`(() => {
      const f = document.querySelector('${selector}'), r = f.getBoundingClientRect(), b = f.closest('.local-agent__body');
      const end = Math.min(r.bottom, document.querySelector('.local-agent__composer').getBoundingClientRect().top);
      return { x: r.left + r.width / 2, y: (Math.max(r.top, b.getBoundingClientRect().top) + end) / 2,
        height: r.height, outer: b.scrollTop, follows: b.dataset.followingTail === 'true' };
    })()`);
    return { ...pane, ...await child(`({ yInside: scrollY + document.body.scrollTop, limit: document.body.scrollHeight - innerHeight,
      tick: Number(document.querySelector('output').textContent) })`) };
  };
  const settle = async () => {
    await child('new Promise(resolve => { let n = 12; function next(){ if (--n) requestAnimationFrame(next); else resolve(true); } next(); })');
    return read();
  };
  const wheel = async deltaY => {
    const { x, y } = await read();
    await cmd('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
    await frame();
    await cmd('Input.dispatchMouseEvent', { type: 'mouseWheel', x, y, deltaY, deltaX: 0 });
    return settle();
  };
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1394, height: 888, deviceScaleFactor: 1, mobile: false });
  const openPlayer = async viewport => {
    await navigate('reader-workbench', { artifactOpening: 'scroll' });
    await until("document.querySelector('.interactive-preview--inline[data-preview-ready=true] iframe')");
    if (!viewport) return;
    // The same player hosted in an app shell keeps its own scrollable viewport.
    await child(`(() => {
      document.documentElement.style.cssText = 'height:100%;overflow:hidden';
      document.body.style.cssText = 'height:100%;overflow-y:auto';
    })()`);
    await until("document.querySelector('.interactive-preview--inline[data-viewport-page]')");
  };
  await openPlayer(false);
  const flow = await settle(), up = await wheel(-120), still = await settle();
  // The square canvas follows the width available in the current workbench.
  const contentHeight = await child("document.querySelector('canvas').getBoundingClientRect().width + 360");
  await record('preview-playing-in-transcript', { flow, up, still, contentHeight }, Math.abs(flow.height - contentHeight) <= 1 &&
    flow.limit === 0 && up.yInside === 0 && flow.follows && !up.follows && Math.abs(flow.outer - up.outer - 120) <= 1 &&
    still.outer === up.outer && still.tick > up.tick && up.tick > flow.tick);
  await child("document.querySelector('button').click()");
  const pause = await settle(), down = await wheel(120);
  await child("document.querySelector('button').click()");
  const play = await settle();
  await record('preview-playing-return', { pause, down, play }, pause.tick === down.tick && play.tick > down.tick &&
    play.yInside === 0 && play.follows && play.outer === flow.outer && play.height === flow.height);
  await openPlayer(true);
  const start = await settle();
  assert(start.limit > 200 && start.follows && start.outer > 120, JSON.stringify(start));
  const room = await evaluate(`(() => {
    const card = document.querySelector('.interactive-preview--inline'), body = card.closest('.local-agent__body');
    const top = body.getBoundingClientRect().top, editor = document.querySelector('.local-agent__composer').getBoundingClientRect();
    return { available: editor.top - top - Math.min(40, body.clientHeight * .14), height: card.getBoundingClientRect().height };
  })()`);
  await record('preview-above-composer', room, room.height <= room.available + 1);
  const distance = Math.round(start.limit * .85);
  const playing = await wheel(distance), held = await settle();
  await record('preview-playing-scroll', { start, playing, held }, held.tick > playing.tick && playing.tick > start.tick &&
    Math.abs(playing.yInside - distance) <= 1 && held.yInside === playing.yInside && held.outer === start.outer && held.follows);
  await child("document.querySelector('button').click()");
  const paused = await wheel(-90), stopped = await settle();
  await child("document.querySelector('button').click()");
  const resumed = await settle();
  await record('preview-pause-and-resume', { paused, stopped, resumed }, paused.tick === stopped.tick && resumed.tick > stopped.tick &&
    Math.abs(held.yInside - paused.yInside - 90) <= 1 && resumed.yInside === paused.yInside && resumed.outer === start.outer);
  const top = await wheel(-resumed.yInside);
  const history = await wheel(-120), idle = await settle();
  await record('preview-scroll-into-history', { top, history, idle }, top.yInside === 0 && top.outer === start.outer &&
    top.follows && !history.follows && history.outer < start.outer - 50 && history.outer === idle.outer && idle.tick > history.tick);
  await child('document.body.scrollTo(0, document.body.scrollHeight)');
  const bottom = await settle(), latest = await wheel(160);
  await record('preview-scroll-to-tail', { bottom, latest }, bottom.outer === history.outer && bottom.yInside === bottom.limit &&
    latest.yInside === latest.limit && latest.follows && latest.outer === start.outer);
  // Start again without any preceding upward input in the child, so a stale
  // gesture cannot mask a race between native scroll and posted messages.
  await openPlayer(true);
  const fresh = await settle(), direct = await wheel(-120), released = await settle();
  await record('preview-scroll-from-rest', { fresh, direct, released }, fresh.follows && fresh.yInside === 0 &&
    !direct.follows && direct.outer < fresh.outer - 50 && released.outer === direct.outer && released.tick > direct.tick);
}

// Exercise real DOM/iframe boundaries, not just the values announced by the bridge.
export async function checkPreviewBoundaries({navigate,evaluate,cmd,until,frame,frameContent,click,key,record}) {
  const card='[data-preview-artifact]', frameSel=card+' iframe';
  const box=()=>evaluate(`(()=>{const el=document.querySelector('${card}'),f=el.querySelector('iframe'),b=f.getBoundingClientRect(),r=el.getBoundingClientRect();return {w:b.width,h:b.height,left:b.left,right:b.right,top:b.top,bottom:b.bottom,slot:r.width,cx:(r.left+r.right)/2,view:innerWidth,overflow:document.documentElement.scrollWidth>innerWidth,read:window.previewLayout.reads(el.dataset.previewArtifact),same:f===window.boundaryFrame};})()`);
  const wait=ms=>new Promise(r=>setTimeout(r,ms));
  const pane=async w=>{await evaluate(`window.previewLayout.configure(${w},14,1)`);await frame();};
  async function open(id,where='inline',w=1100){await navigate('preview-layout',{[where]:id});await pane(w);await until(`document.querySelector('${card}')?.dataset.previewReady==='true'`);await evaluate(`void(window.boundaryFrame=document.querySelector('${frameSel}'))`);await frame();}
  const child=expr=>frameContent(frameSel,expr);
  async function converged(label){await wait(300);const sample=await evaluate(`new Promise(done=>{let a=[],n=0;function f(){const r=document.querySelector('${frameSel}').getBoundingClientRect();a.push([r.width,r.height]);if(++n===25)done(a);else requestAnimationFrame(f)}requestAnimationFrame(f)})`);assert.equal(new Set(sample.map(s=>s.join(':'))).size,1,label+': repeated sizing '+JSON.stringify(sample));const b=await box();assert(b.same&&b.read===1&&!b.overflow&&b.w>0&&b.h>0,label+': '+JSON.stringify(b));return b;}
  await cmd('Emulation.setDeviceMetricsOverride',{width:1300,height:800,deviceScaleFactor:1,mobile:false});
  for (const id of ['plain', 'adaptive', 'paper', 'branded']) {
    await open(id);
    const palette = () => child(`(() => {
      const style = getComputedStyle(${id === 'branded' ? 'document.body' : 'document.documentElement'});
      const brand = document.querySelector('strong');
      return [style.color, style.backgroundColor, brand && getComputedStyle(brand).color];
    })()`);
    // Keep the embedded engine's preference light while the host changes.
    await evaluate(`document.querySelector('${frameSel}').style.colorScheme='light'`);
    const light = await palette();
    await evaluate("document.documentElement.dataset.theme='dark'");
    await frame();
    const dark = await palette();
    await evaluate("document.documentElement.dataset.theme='light'");
    await frame();
    assert.deepEqual(await palette(), light, id + ' restores its original palette');
    const fixed = ['rgb(23, 39, 70)', 'rgb(255, 246, 226)', 'rgb(29, 84, 196)'];
    await record('preview-palette-' + id, {light, dark}, id === 'paper' || id === 'branded'
      ? [light, dark].every(colors => fixed.every((color, i) => colors[i] === color))
      : light[0] !== dark[0] && light[1] !== dark[1] && dark[0] !== dark[1]);
  }
  await open('hitTest', 'inline', 325);
  const state = key => `document.querySelector('${card}').dataset.previewCheck === '${key}'`;
  await until(state('obstructed'));
  await pane(820);
  await until(state('outside'));
  const resized = await box();
  assert(resized.same && resized.read === 1);
  await child("document.querySelector('input').style.top='60px'");
  await until(state('measured'));
  await record('preview-hit-test-resize', resized, true);
  await open('scrolledOptions');
  await until(state('outside'));
  await child("document.querySelector('main').scrollTop=100");
  await until(state('measured'));
  await record('preview-nested-scroll', await box(), true);
  await open('many');
  await until(state('partial'));
  await record('preview-bounded-check', await box(), true);
  await open('centered');
  for (const width of [1100, 360, 950]) {
    await pane(width);
    const fit = await converged('centered component');
    const component = await child('document.querySelector("main").getBoundingClientRect().width');
    const expected = width > 650 ? component === 580 && fit.w <= 648 : component > 200 && fit.w <= width;
    await record('preview-centered-' + width, { fit, component }, expected && Math.abs(fit.left + fit.w / 2 - fit.cx) < 1);
  }
  await open('responsive');const warm=await converged('responsive idle');assert(warm.w>650,'must not settle in its narrow breakpoint');
  // The sandboxed frame can reject a scripted focus() before a user gesture.
  const draft = await child(`(() => {
    const r = document.querySelector('#draft').getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
  })()`);
  for (const type of ['mousePressed', 'mouseReleased']) {
    await cmd('Input.dispatchMouseEvent', { type, x: warm.left + draft.x, y: warm.top + draft.y, button: 'left', clickCount: 1 });
  }
  await frame();
  assert.equal(await child("document.activeElement === document.querySelector('#draft')"), true, 'draft must be focused before resize');
  await child(`(()=>{const e=document.querySelector('#draft');e.value='保留草稿 abc';e.setSelectionRange(1,3);return e.value;})()`);
  for(const w of [365,820,250,1100,460,1050])await pane(w);
  const back=await converged('rapid split');assert(back.w>650,'reopening a wide pane must not preserve the narrow breakpoint: '+JSON.stringify(back));const edit=await child(`(()=>{const e=document.querySelector('#draft');return [e.value,e.selectionStart,e.selectionEnd,document.activeElement===e]})()`);assert.deepEqual(edit,['保留草稿 abc',1,3,true]);await record('preview-reflow-without-reload',{warm,back,edit},true);
  await open('dynamic');const a=await converged('initial natural');await child(`document.querySelector('#block').style.width='640px'`);await wait(170);const b=await box();await child(`document.querySelector('#block').style.width='110px'`);const c=await converged('width-only replacement');assert(b.w>a.w+300&&c.w<a.w-8,JSON.stringify([a,b,c]));
  await evaluate(`document.querySelector('${card}').hidden=true`);await frame();await child(`document.querySelector('#block').style.width='280px'`);await evaluate(`document.querySelector('${card}').hidden=false`);const restored=await converged('hidden then shown');assert(Math.abs(restored.w-280)<2);await record('preview-dynamic-and-hidden',{a,b,c,restored},true);
  for(const place of ['inline','reader']){
    await open('poster',place,210);const p=await converged(place+' 4K');assert(p.w<=210.5&&p.h>18&&Math.abs(p.w/8-p.h)<2,JSON.stringify(p));
    await click(frameSel);await until('window.previewLayout.activations()===1');
    await pane(1000);const big=await converged('wide canvas resize');assert(big.w>p.w*2&&Math.abs(big.w/8-big.h)<2);await record('preview-4k-'+place,{p,big},true);
    await open('wrappable',place,260);const wrap=await converged('long words');const sw=await child('[innerWidth,document.documentElement.scrollWidth]');assert(sw[1]<=sw[0]+1&&wrap.w<=261);await record('preview-wrap-'+place,{wrap,sw},true);
    await open('tall', place, 420);
    const tall = await converged('long page');
    const bottom = await child(`(() => {
      const s = document.scrollingElement;
      s.scrollTop = s.scrollHeight;
      const b = document.querySelector('#tail').getBoundingClientRect();
      return { scroll: s.scrollTop, visible: b.bottom <= innerHeight + 1 && b.top >= 0 };
    })()`);
    const toggle = card + ' .interactive-preview__expand';
    if (place === 'reader') {
      assert(tall.h <= 800 && bottom.scroll > 14000 && bottom.visible, JSON.stringify([tall, bottom]));
      assert.equal(await evaluate(`!!document.querySelector('${toggle}')`), false);
    } else {
      assert(tall.h === 16000 && bottom.scroll === 0 && bottom.visible, JSON.stringify([tall, bottom]));
      const excerpt = () => evaluate(`(() => {
        const el = document.querySelector('${card}');
        const probe = document.createElement('div');
        probe.style.cssText = 'position:absolute;height:var(--preview-room)';
        el.append(probe);
        const room = probe.getBoundingClientRect().height;
        probe.remove();
        return { room, shown: el.querySelector('.interactive-preview__body').clientHeight,
          expanded: el.querySelector('.interactive-preview__expand').ariaExpanded };
      })()`);
      const clipped = await excerpt();
      assert(clipped.room > 0 && clipped.expanded === 'false' && Math.abs(clipped.shown - 2.5 * clipped.room) <= 1, JSON.stringify(clipped));
      await click(toggle);
      const full = await excerpt();
      assert(full.expanded === 'true' && full.shown === tall.h, JSON.stringify(full));
      await evaluate(`document.querySelector('${toggle}').scrollIntoView({block:'end'})`);
      await frame();
      const last = await box();
      const tail = await child(`(() => {const r = document.querySelector('#tail').getBoundingClientRect(); return [r.left + r.width/2, r.top + r.height/2]})()`);
      for (const type of ['mousePressed', 'mouseReleased']) {
        await cmd('Input.dispatchMouseEvent', { type, x: last.left + tail[0], y: last.top + tail[1], button: 'left', clickCount: 1 });
      }
      await until('window.previewLayout.activations()===1');
      await click(toggle);
      assert.deepEqual(await excerpt(), clipped);
      await converged('collapse without reload');
      await record('preview-inline-excerpt', { clipped, full }, true);
      // A late script failure reports an error but leaves the document interactive.
      await child(`(() => {
        const script = document.createElement('script');
        script.textContent = "setTimeout(() => { throw Error('late preview failure '.repeat(12)); }, 0)";
        document.head.append(script);
      })()`);
      await until(`document.querySelector('${card} [role=alert]')?.textContent.includes('late preview failure')`);
      assert.deepEqual(await excerpt(), clipped);
      await click(toggle);
      assert.equal((await excerpt()).expanded, 'true');
      await click(toggle);
      assert.deepEqual(await excerpt(), clipped);
      // The alert above the frame pushes this control beyond the visible excerpt.
      await child(`document.querySelector('#tail').style.cssText = 'position:absolute; top:${clipped.shown - 100}px; height:30px'`);
      await key('Tab', 'Tab', 8);
      await until(`document.querySelector('${toggle}')?.ariaExpanded === 'true'`);
      assert.equal(await child('document.activeElement.id'), 'tail');
      await click(toggle);
      assert.deepEqual(await excerpt(), clipped);
      await record('preview-error-keeps-excerpt', await converged('late script failure'), true);
    }
    await record('preview-16k-' + place, { tall, bottom }, true);
    await open('relativeHeight',place,600);const rel=await converged('vh minus 3');assert(rel.h>350,'viewport-derived height collapsed');await record('preview-height-feedback-'+place,rel,true);
  }
  await open('scriptError');await until(`document.querySelector('${card} [role=alert]')?.textContent.includes('fixture preview error')`);assert(await evaluate(`window.previewLayout.reads('scriptError')===1`));await record('preview-error-is-local',{error:await evaluate(`document.querySelector('${card} [role=alert]').textContent`)},true);
}
