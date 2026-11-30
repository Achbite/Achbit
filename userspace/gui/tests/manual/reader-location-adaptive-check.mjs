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
  await evaluate(`window.readerWorkbench.openDocument('responsive.html')`); await until(q(frameSelector));
  await until(`${q(frameSelector)}.getBoundingClientRect().width>300`); await evaluate(`void (window.readerFrame=${q(frameSelector)})`);
  const measure=async()=>{
    const chrome=await evaluate(`(()=>{const f=${q(frameSelector)},r=f.getBoundingClientRect(),b=f.parentElement.getBoundingClientRect();return {panel:b.width,width:r.width,height:r.height,same:f===window.readerFrame,isolated:f.getAttribute('sandbox')==='',selects:${q(visiblePane)}.querySelectorAll('.document-preview__toolbar select').length}})()`);
    const layout=await frameContent(frameSelector,`({width:innerWidth,height:innerHeight,columns:getComputedStyle(document.querySelector('main')).gridTemplateColumns.split(' ').length,scrollWidth:document.documentElement.scrollWidth})`);
    assert.ok(Math.abs(chrome.panel-chrome.width)<1 && Math.abs(chrome.width-layout.width)<1 && Math.abs(chrome.height-layout.height)<1);
    assert.ok(chrome.same&&chrome.isolated&&chrome.selects===0&&layout.scrollWidth===layout.width); return layout;
  };
  const split=await measure(); await click(expand); await until(q('.local-agent--expanded')); const full=await measure();
  assert.ok(split.width<full.width && split.columns===1 && full.columns===2);
  await metrics(570); const narrow=await measure(); assert.equal(narrow.columns,1); assert.ok(narrow.width<full.width);
  await record('html-automatic-panel-reflow',{split,full,narrow},true);
  await open(); const r=await evaluate(q(frameSelector)+'.getBoundingClientRect().toJSON()'); await at(r.left+40,r.top+r.height/2);
  await until('!'+q(location)+'.open'); await record('location-dismisses-on-sandboxed-document',{frameStillMounted:await evaluate(`window.readerFrame===${q(frameSelector)}`)},true);
  await metrics(1200);
  for(const mode of ['adaptive','fixed']) {
    await navigate('reader-workbench',{pageTools:mode}); await click('[data-ui-action="reader.browser.tools"]'); await until(q('.native-browser-tools'));
    assert.equal(await evaluate(`document.querySelectorAll('.native-browser-tools select').length`),0); assert.ok(await evaluate(`!!${q('[data-ui-action="reader.browser.find"]')}`));
    if(mode==='adaptive') await click('[data-ui-action="reader.browser.zoom-in"]');
    assert.deepEqual(await evaluate('window.pageToolActions'),mode==='adaptive'?[{action:'setZoom',zoom:1.1}]:[]);
    await record('browser-page-tools-'+mode,{selector:false,actions:await evaluate('window.pageToolActions')},true);
  }
}
