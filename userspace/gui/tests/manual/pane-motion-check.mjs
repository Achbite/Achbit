import assert from 'node:assert/strict';

// TCR: .task-artifacts/T-069-GUI_Design_Audit-20261210/workbench-motion-TCR.md
const toggle = '[data-ui-action="reader.controls.toggle"]';
const treeToggle = '[data-ui-action="reader.controls.toggle-tree"]';

function geometry() {
  const q = selector => document.querySelector(selector);
  const rect = element => {
    if (!element) return null;
    const { x, y, width, height } = element.getBoundingClientRect();
    return [x, y, width, height].map(v => Math.round(v * 100) / 100);
  };
  const list = q('#achbit-navigation-content'), nav = q('.achbit-gui-navigation-body');
  const body = q('.local-agent__body'), pane = q('.local-agent__reader'), area = q('.local-agent__viewport');
  const grip = q('.reader-resize'), tree = q('.reader-tree-panel');
  // Both paper surfaces extend into the resize target.
  const chatEdge = parseFloat(getComputedStyle(q('.local-agent'), '::before').right);
  const readerEdge = parseFloat(getComputedStyle(q('.local-agent'), '::after').left);
  const cardGap = grip?.getBoundingClientRect().width
    ? pane.getBoundingClientRect().left - area.getBoundingClientRect().right + chatEdge + readerEdge : null;
  const message = [...body.querySelectorAll('[data-message-id]')].find(el => el.getBoundingClientRect().bottom > body.getBoundingClientRect().top + 5);
  return {
    navigation: rect(nav), listScroll: list.scrollTop, row: rect(q('[data-sidebar-id="pane-session-17"]')),
    brand: rect(q('.achbit-gui-sidebar-brand')), paints: [getComputedStyle(nav).backgroundColor, getComputedStyle(list).maskImage,
      getComputedStyle(q('.achbit-gui-titlebar')).backgroundColor],
    input: rect(q('.local-agent__composer-shell')), message: message?.dataset.messageId,
    rootScroll: [document.documentElement.scrollLeft, document.body.scrollLeft, q('#root').scrollLeft],
    pane: rect(pane), paneOpacity: Number(getComputedStyle(pane).opacity), leaving: pane.hasAttribute('data-pane-leaving'),
    inert: pane.inert, tree: rect(tree), treeInert: tree?.inert, treeOpacity: tree ? Number(getComputedStyle(tree).opacity) : null,
    cardGap, centered: chatEdge === readerEdge, hitWidth: rect(grip)?.[2] ?? 0,
  };
}

async function checkFileReading({ evaluate, until, click, cmd, frame }) {
  const pane = '.reader-pane:not([hidden])';
  const link = pane + ' .document-preview__markdown a[href="../README.md#build-from-source"]';
  const scroller = `document.querySelector('${pane} .local-agent__resource-body')`;
  const hasHeading = `[...document.querySelectorAll('${pane} .document-preview__markdown h2')].some(h => h.textContent === 'Build from source')`;
  const openAnchor = async () => {
    await evaluate('window.readerWorkbench.openDocument()');
    await until(`document.querySelector(${JSON.stringify(link)})`);
    await click(link);
    await until(`${hasHeading} && ${scroller}.scrollTop > 0`);
    await frame();
  };
  const reopen = async () => {
    await click(toggle);
    await until("!document.querySelector('.local-agent--reading')");
    await click(toggle);
    await until("document.querySelector('.local-agent--reading')");
    await frame();
  };
  await openAnchor();
  const anchored = await evaluate(scroller + '.scrollTop');
  const point = await evaluate(`(() => { const {x,y,width,height} = ${scroller}.getBoundingClientRect(); return {x:x+width/2,y:y+height/2}; })()`);
  await cmd('Input.dispatchMouseEvent', {type:'mouseWheel', ...point, deltaX:0, deltaY:-620});
  await until(`${scroller}.scrollTop < ${anchored} - 300`);
  await frame();
  const reading = await evaluate(scroller + '.scrollTop');
  await reopen();
  const reopened = await evaluate(scroller + '.scrollTop');
  await openAnchor();
  const explicit = await evaluate(scroller + '.scrollTop');

  await evaluate("window.readerWorkbench.openDocument('responsive.html')");
  const iframe = `document.querySelector('${pane} iframe')`;
  await until(iframe);
  const frameIdentity = async () => {
    const { result } = await cmd('Runtime.evaluate', { expression: iframe });
    try {
      const { node } = await cmd('DOM.describeNode', { objectId: result.objectId });
      return [node.backendNodeId, node.frameId];
    } finally { await cmd('Runtime.releaseObject', { objectId: result.objectId }); }
  };
  const before = await frameIdentity();
  await reopen();
  const after = await frameIdentity();
  return { anchored, reading, reopened, explicit, sameFrame:!!before[1] && JSON.stringify(before) === JSON.stringify(after) };
}

export async function checkPaneMotion({ navigate, cmd, click, evaluate, until, frame, record, observeTrace }) {
  const cases = [];
  const previousViewport = await evaluate('({width:innerWidth,height:innerHeight,deviceScaleFactor:devicePixelRatio,mobile:false})');
  const trace = async (selector, repeat = 1) => {
    await evaluate(`(() => {
      const sample = ${geometry}; window.paneFrames = [sample()]; let id;
      function tick(){ window.paneFrames.push(sample()); id=requestAnimationFrame(tick); }
      id=requestAnimationFrame(tick); window.finishPaneTrace=()=>{cancelAnimationFrame(id);return window.paneFrames;};
    })()`);
    for (let i = 0; i < repeat; i++) await click(selector);
    await evaluate('new Promise(r=>setTimeout(r,230))'); await frame();
    return evaluate('window.finishPaneTrace()');
  };
  for (const [width, height, theme, motion] of [
    [1710,989,'light','no-preference'], [1440,810,'dark','no-preference'], [880,720,'light','no-preference'],
    [482,740,'light','no-preference'], [1440,810,'light','reduce'],
  ]) {
    await cmd('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
    await cmd('Emulation.setEmulatedMedia', { features: [{ name:'prefers-reduced-motion',value:motion }] });
    await navigate('reader-workbench', { paneMotion: '1', surfaceReview: '1', language: 'zh-CN', width: String(width) });
    await until(`document.querySelector('${toggle}')?.getAttribute('aria-pressed') === 'true' && document.querySelector('[data-sidebar-id="pane-session-59"]') && document.querySelector('.local-agent__body [data-message-id]')`);
    await evaluate(`document.documentElement.dataset.theme=${JSON.stringify(theme)}`);
    if (width === 880) await click('.achbit-gui-navigation-toggle');
    await evaluate("document.querySelector('#achbit-navigation-content').scrollTop=400");
    const wheelAt = await evaluate("(()=>{const r=document.querySelector('.local-agent__body').getBoundingClientRect();return{x:r.left+40,y:r.top+r.height/3}})()");
    await cmd('Input.dispatchMouseEvent', { type:'mouseWheel', ...wheelAt, deltaX:0, deltaY:-820 });
    await frame();
    await until("!document.querySelector('.local-agent__body').hasAttribute('data-following-tail')");
    await evaluate('document.fonts.ready'); await evaluate('new Promise(r=>setTimeout(r,220))');
    const close = await trace(toggle), open = await trace(toggle);
    const initial = close[0], final = open.at(-1);
    const stable = sample => ['navigation','listScroll','row','brand','paints','rootScroll'].every(k => JSON.stringify(sample[k]) === JSON.stringify(initial[k]));
    const gap = !final.hitWidth || (final.cardGap === 3 && final.centered && final.hitWidth >= 6);
    const fades = close.some(s => s.leaving && s.inert && s.paneOpacity > 0 && s.paneOpacity < 1);
    const rapid = await trace(toggle, 2);
    const fixed = [...close, ...open, ...rapid].every(stable);
    const inputHeld = [...close.filter(sample => sample.leaving), final]
      .every(sample => JSON.stringify(sample.input) === JSON.stringify(initial.input));
    const reversed = await evaluate(`document.querySelector('${toggle}').getAttribute('aria-pressed') === 'true' && !document.querySelector('[data-pane-leaving]')`);
    const row={width, height, theme, motion, fixed, inputHeld, gap, fades, reversed, initial, closed:close.at(-1), final,
      frameCounts:[close.length, open.length, rapid.length]};
    observeTrace?.({width, theme, motion, close, open, rapid});
    if (width === 1710) {
      const openedTree = await trace(treeToggle), closedTree = await trace(treeToggle);
      row.tree = { open:openedTree.at(-1), close:closedTree.at(-1),
        fading:closedTree.some(s => s.treeInert && s.treeOpacity > 0 && s.treeOpacity < 1) };
      await evaluate("document.querySelector('.reader-resize').focus({preventScroll:true})");
      const ratio=await evaluate("Number(document.querySelector('.reader-resize').getAttribute('aria-valuenow'))");
      for (const type of ['keyDown','keyUp']) await cmd('Input.dispatchKeyEvent',{type,key:'ArrowLeft',code:'ArrowLeft',windowsVirtualKeyCode:37});
      await frame();
      row.keyboardResize = await evaluate("Number(document.querySelector('.reader-resize').getAttribute('aria-valuenow'))") !== ratio;
      row.file = await checkFileReading({ evaluate, until, click, cmd, frame });
      await click('.achbit-gui-sidebar-settings');
      await until("document.querySelector('.settings-navigation-slot .settings-nav-item')");
      assert.equal(await evaluate("document.querySelector('.achbit-gui-navigation-toggle') === null"), true);
      await click('.achbit-local-agent-settings__close');
      await until("document.querySelector('.achbit-gui-navigation-toggle') && !document.querySelector('.achbit-gui-settings-panel')");
      row.settings = true;
    }
    if (width === 482) {
      await click('.achbit-gui-navigation-toggle');
      await until("document.querySelector('.achbit-gui-shell').inert && document.querySelector('.achbit-gui-navigation-backdrop')");
      await frame();
      await click('.achbit-gui-navigation-toggle');
      await until("!document.querySelector('.achbit-gui-shell').inert && !document.querySelector('.achbit-gui-navigation-backdrop')");
      row.drawer = true;
    }
    cases.push(row);
  }
  await cmd('Emulation.setDeviceMetricsOverride', { width:482, height:740, deviceScaleFactor:1, mobile:false });
  await navigate('reader-workbench', { paneMotion:'empty', surfaceReview:'1' });
  await until(`document.querySelector('${toggle}')?.getAttribute('aria-pressed') === 'true'`);
  const emptyNavigation = await evaluate("document.querySelector('.achbit-gui-navigation-body').getBoundingClientRect().y");
  await click(toggle); await until("!document.querySelector('.local-agent--reading')");
  assert.equal(await evaluate("document.querySelector('.achbit-gui-navigation-body').getBoundingClientRect().y"),emptyNavigation);
  await cmd('Emulation.setEmulatedMedia', { features: [] });
  const ok = cases.every(c => c.fixed && c.inputHeld && c.gap && c.reversed && !!c.initial.message && c.final.message === c.initial.message
    && (!c.file || c.file.reading === c.file.reopened && c.file.explicit === c.file.anchored && c.file.sameFrame)
    && c.fades === (c.motion !== 'reduce') && (!c.tree || c.tree.fading && c.keyboardResize && c.settings) && (c.width !== 482 || c.drawer));
  await record('workbench-pane-motion', cases, ok);
  await cmd('Emulation.setDeviceMetricsOverride', previousViewport);
  assert.ok(ok, 'Reader navigation, seam, focusable divider, reading position and local panel transitions must hold');
}
