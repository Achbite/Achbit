import assert from 'node:assert/strict';

export async function checkReaderLocationAndSize({ navigate, evaluate, until, click, key, frame, frameContent, cmd, record }) {
  const q = s => `document.querySelector(${JSON.stringify(s)})`;
  const visiblePane = '.reader-pane:not([hidden])', location = visiblePane+' .reader-location';
  const summary = location+' > summary', copy = location+' .reader-location-detail button';
  const tree = '[data-ui-action="reader.controls.toggle-tree"]', expand = '[data-ui-action="reader.controls.toggle-expanded"]';
  const frameSelector = visiblePane+' iframe.document-preview__html';
  const metrics = async width => {await cmd('Emulation.setDeviceMetricsOverride',{width,height:850,deviceScaleFactor:1,mobile:false});await frame();};
  const at=async(x,y)=>{for(const [type,extra] of [['mouseMoved',{}],['mousePressed',{button:'left',buttons:1,clickCount:1}],['mouseReleased',{button:'left',clickCount:1}]]) await cmd('Input.dispatchMouseEvent',{type,x,y,...extra}); await frame();};
  const open=async()=>{await click(summary);await until(`${q(location)}.open && ${q(copy)}`);};
  await metrics(1280); await navigate('reader-workbench',{changeOverlay:'split'}); await until(q(summary));
  await open(); await click(copy); assert.deepEqual(await evaluate('window.readerWorkbench.copies'),['/fixture/Agent.md']);
  assert.ok(await evaluate(q(location)+'.open'),'inside copy is an action, not an outside dismissal');
  const blank=await evaluate(`(()=>{const r=${q(visiblePane+' .local-agent__resource-body')}.getBoundingClientRect();const x=r.left+32,y=r.top+175;return {x,y,blank:!document.elementFromPoint(x,y)?.closest('button,summary,input,a[href],.reader-location-detail')};})()`);
  assert.ok(blank.blank); await at(blank.x,blank.y); await until('!'+q(location)+'.open');
  await open(); await click(tree); await until(`!${q(location)}.open && ${q(tree)}.getAttribute('aria-pressed')==='true'`); await click(tree);
  await evaluate(q(summary)+'.focus()'); await key('Enter'); await until(q(copy)); await key('Tab'); assert.ok(await evaluate(`document.activeElement===${q(copy)}`));
  await key('Escape'); await until(`!${q(location)}.open && document.activeElement===${q(summary)}`);
  await record('location-outside-and-keyboard',{copied:'/fixture/Agent.md',blank:blank.blank,focusReturned:true,firstClickOperatedTree:true},true);
  await click(tree); await until(`${q(tree)}.getAttribute('aria-pressed')==='true'`);
  await evaluate(`window.readerWorkbench.openDocument('responsive.html')`); await until(q(frameSelector));
  const treeOpen = () => evaluate(`${q(tree)}.getAttribute('aria-pressed')==='true'`);
  assert.equal(await treeOpen(), false, 'rendered HTML gets the space even if the prior text file used the tree');
  const source = visiblePane+' .document-preview__toolbar button[aria-pressed]';
  await click(source); await until(`${q(source)}.getAttribute('aria-pressed')==='true'`);
  assert.equal(await treeOpen(), true, 'viewing source restores file navigation');
  await click(source); await until(q(frameSelector)); assert.equal(await treeOpen(), false);
  await click(tree); await frame(); assert.equal(await treeOpen(), true, 'the tree may still be opened during review');
  await click(tree); await frame(); assert.equal(await treeOpen(), false);
  await until(`${q(frameSelector)}.getBoundingClientRect().width>300`); await evaluate(`void (window.readerFrame=${q(frameSelector)})`);
  const measure=async()=>{
    // Read both documents in the settled layout. The sidebar animates across the narrow breakpoint.
    await frame();
    await evaluate(`Promise.all(document.getAnimations().filter(a=>a instanceof CSSTransition &&
      ['grid-template-columns','width','inline-size'].includes(a.transitionProperty)).map(a=>a.finished.catch(()=>{}))).then(()=>true)`);
    await frame();
    const chrome=await evaluate(`(()=>{const f=${q(frameSelector)},r=f.getBoundingClientRect(),b=f.parentElement.getBoundingClientRect();return {panel:b.width,width:r.width,height:r.height,same:f===window.readerFrame,isolated:f.getAttribute('sandbox')==='',selects:${q(visiblePane)}.querySelectorAll('.document-preview__toolbar select').length}})()`);
    const layout=await frameContent(frameSelector,`({width:innerWidth,height:innerHeight,columns:getComputedStyle(document.querySelector('main')).gridTemplateColumns.split(' ').length,scrollWidth:document.documentElement.scrollWidth})`);
    assert.ok(Math.abs(chrome.panel-chrome.width)<1 && Math.abs(chrome.width-layout.width)<1 && Math.abs(chrome.height-layout.height)<1);
    assert.ok(chrome.same&&chrome.isolated&&chrome.selects===0&&layout.scrollWidth===layout.width); return layout;
  };
  const split=await measure(); await click(expand); await until(q('.local-agent--expanded')); const full=await measure();
  assert.ok(split.width<full.width && split.columns===1 && full.columns===2);
  await metrics(570); const narrow=await measure(); assert.equal(narrow.columns,1); assert.ok(narrow.width<full.width);
  await record('html-automatic-panel-reflow',{split,full,narrow},true);
  const hit = await evaluate(`(() => { const trigger = ${q(summary)}, b = trigger.getBoundingClientRect(); return trigger.contains(document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2)); })()`);
  assert.ok(hit, 'the 570px titlebar must leave the file-location action reachable');
  await evaluate(q(summary) + '.focus()'); await key('Enter'); await until(q(copy));
  await key('Tab'); assert.ok(await evaluate(`document.activeElement === ${q(copy)}`));
  await key('Escape'); await until(`!${q(location)}.open && document.activeElement === ${q(summary)}`);
  await record('narrow-reader-location-hit-and-focus', { width: 570, hit, focusReturned: true }, true);
  await open(); const r=await evaluate(q(frameSelector)+'.getBoundingClientRect().toJSON()'); await at(r.left+40,r.top+r.height/2);
  await until('!'+q(location)+'.open'); await record('location-dismisses-on-sandboxed-document',{frameStillMounted:await evaluate(`window.readerFrame===${q(frameSelector)}`)},true);
  for (const mode of ['adaptive','fixed']) {
    await metrics(mode === 'adaptive' ? 340 : 1200);
    await navigate('reader-workbench', {pageTools:mode});
    const action = name => '[data-ui-action="reader.browser.' + name + '"]';
    const menu = '[role="menu"].native-browser-menu';
    const focused = name => `document.activeElement === ${q(action(name))}`;
    assert.equal(await evaluate('window.pageSurface().reason'), 'visible');
    assert.equal(await evaluate(`!!${q(action('find'))}`), false);
    await click(action('review'));
    await click(action('tools'));
    await until(q(menu));
    const bounds = await evaluate(`(()=>{const m=${q(menu)}.getBoundingClientRect(),b=${q(action('tools'))}.getBoundingClientRect();return {left:m.left,right:m.right,anchor:b.right,available:innerWidth}})()`);
    assert.ok(bounds.left >= 8 && bounds.right <= bounds.available && Math.abs(bounds.right-bounds.anchor) <= 1, JSON.stringify(bounds));
    assert.equal(await evaluate('window.pageSurface().reason'), 'covered');
    assert.ok(await evaluate(`document.activeElement === ${q(menu)}`));
    await key('End'); assert.ok(await evaluate(focused('close-page')));
    await key('Escape'); await until(`!${q(menu)} && ${focused('tools')}`);
    assert.equal(await evaluate('window.pageSurface().reason'), 'visible');
    await key('ArrowDown'); await until(focused('find')); await key('Enter');
    await until(focused('find-text')); await key('Escape');
    await click(action('tools')); await until(q(menu));
    assert.equal(await evaluate(`${q(menu)}.querySelectorAll('select').length`),0);
    assert.equal(await evaluate(`!!${q(action('zoom-in'))}`),mode === 'adaptive');
    if (mode === 'adaptive') await click(action('zoom-in'));
    await click(action('close-page')); await until('!'+q(menu));
    const actions=await evaluate('window.pageToolActions');
    assert.deepEqual(actions, [{action:'review'}, ...(mode==='adaptive'?[{action:'setZoom',zoom:1.1}]:[]), {action:'close'}]);
    await record('browser-page-tools-'+mode,{bounds,actions,coveredThenReleased:true,keyboardFocusRestored:true},true);
  }
}
