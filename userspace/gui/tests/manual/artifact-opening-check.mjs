import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

// Use the same ordinary Markdown link and output button as the desktop user; never request an interactive tab from the test.
export async function checkArtifactOpening({ navigate, click, key, cmd, evaluate, frame, frameContent, until, record }, actualSample = false) {
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await navigate('reader-workbench', { artifactOpening: actualSample ? 'sample' : 'versions' });
  const link = id => `.local-agent__transcript a[data-artifact-link="artifact://artifact:${id}"]`;
  const visible = '.reader-pane:not([hidden])', active = visible + ' .interactive-preview', iframe = active + ' iframe', passive = visible + ' iframe.document-preview__html';
  const waitForVersion = async id => {
    await until(`document.querySelector(${JSON.stringify(visible+' iframe')})`);
    const opened = await evaluate(`(()=>{const f=document.querySelector(${JSON.stringify(visible+' iframe')});return {sandbox:f.getAttribute('sandbox'),artifact:f.closest('[data-preview-artifact]')?.dataset.previewArtifact??null,reads:[...window.artifactOpening.reads],fileReads:[...window.artifactOpening.fileReads]}})()`);
    assert.equal(opened.artifact, 'artifact:'+id, 'expected exact archive, got '+JSON.stringify(opened));
    assert.equal(opened.sandbox, 'allow-scripts');
    await until(`document.querySelector(${JSON.stringify(active)})?.dataset.previewReady === 'true'`);
    return opened;
  };
  // A physical click in the frame; observation through CDP never grants the parent same-origin access.
  const clickInside = async selector => {
    await frameContent(iframe, `document.querySelector(${JSON.stringify(selector)}).scrollIntoView({block:'nearest'})`);
    // Ready signals document load; the Reader can still be opening or fitting the frame.
    await evaluate(`new Promise((done,reject)=>{let previous='',stable=0;const end=performance.now()+4000;function measure(){const r=document.querySelector(${JSON.stringify(iframe)}).getBoundingClientRect(),now=[r.x,r.y,r.width,r.height].join();stable=r.height>0&&r.width>0&&now===previous?stable+1:0;previous=now;if(stable>=5)done();else if(performance.now()>end)reject(Error('unstable iframe: '+now));else requestAnimationFrame(measure)}measure()})`);
    const offset = await frameContent(iframe, `(()=>{const e=document.querySelector(${JSON.stringify(selector)}),r=e.getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2,innerWidth]})()`);
    const box = await evaluate(`(()=>{const r=document.querySelector(${JSON.stringify(iframe)}).getBoundingClientRect();return [r.x,r.y,r.width,r.height]})()`);
    const p = {x:box[0]+offset[0]*box[2]/offset[2], y:box[1]+offset[1]*box[2]/offset[2]};
    const hit=await evaluate(`(()=>{const e=document.elementFromPoint(${p.x},${p.y});return e===document.querySelector(${JSON.stringify(iframe)})?true:e?.outerHTML.slice(0,240)})()`);
    assert.equal(hit,true,'frame not hit: '+JSON.stringify({selector,offset,box,p,hit}));
    await cmd('Input.dispatchMouseEvent',{type:'mouseMoved',...p});await frame();
    await cmd('Input.dispatchMouseEvent',{type:'mousePressed',...p,button:'left',buttons:1,clickCount:1});
    await cmd('Input.dispatchMouseEvent',{type:'mouseReleased',...p,button:'left',buttons:0,clickCount:1});await frame();
  };
  await until(`document.querySelector(${JSON.stringify(link('review-v1'))})?.textContent.includes('体验多窗口实时预览')`);
  if (!actualSample) {
    for (const theme of ['light', 'dark']) {
      await evaluate(`document.documentElement.dataset.theme='${theme}'`);
      await frame();
      const ink=await evaluate(`(() => {
        const md=document.querySelector('.local-agent__transcript');
        const sample=md.appendChild(document.createElement('span'));
        sample.style.color='var(--ac-accent)';
        const accent=getComputedStyle(sample).color;
        sample.remove();
        const links=['a[data-artifact-link]','a[href^="workspace:"]'].map(selector=>{
          const a=md.querySelector(selector), style=getComputedStyle(a);
          return {color:style.color, decoration:style.textDecorationLine, icon:a.querySelector('svg') && getComputedStyle(a.querySelector('svg')).color};
        });
        return {accent,links};
      })()`);
      await record('reading-links-'+theme,ink,ink.links.every(a=>a.color===ink.accent && a.decoration==='none' && (!a.icon || a.icon===ink.accent)));
    }
    await evaluate("document.documentElement.dataset.theme='light'");
  }
  await click(link('review-v1'));const opened=await waitForVersion('review-v1');
  assert.deepEqual(opened.reads,['artifact:review-v1']);assert.deepEqual(opened.fileReads,[]);
  const isolation = await frameContent(iframe, `({origin:self.origin,host:!!window.__TAURI__,parentReadable:(()=>{try{void parent.document;return true}catch{return false}})()})`);
  assert.deepEqual(isolation,{origin:'null',host:false,parentReadable:false});
  if(actualSample){
    const cards=await frameContent(iframe, `document.querySelectorAll('.win:not([hidden])').length`);assert.equal(cards,3);
    await clickInside('#close-desk-101');assert.equal(await frameContent(iframe, `document.querySelectorAll('.win:not([hidden])').length`),2);
    assert.equal(await frameContent(iframe, `document.querySelector('#win-desk-102').hidden`),false);
    await record('archived-multi-window-from-answer',{opened,isolation,cards,afterHiding:2},true);return;
  }
  await clickInside('#try');assert.equal(await frameContent(iframe,`document.querySelector('#try').textContent`),'v1 · 1');
  await click(link('review-v2'));await waitForVersion('review-v2');assert.equal(await frameContent(iframe,`document.querySelector('#try').textContent`),'v2 · 0');
  await evaluate(`document.querySelector(${JSON.stringify(link('review-v1'))}).focus()`);await key('Enter');await waitForVersion('review-v1');
  assert.equal(await frameContent(iframe,`document.querySelector('#try').textContent`),'v1 · 1');
  assert.deepEqual(await evaluate('window.artifactOpening.reads'),['artifact:review-v1','artifact:review-v2']);
  await click('[data-ui-action="reader.controls.toggle-tree"]');
  const treeFile = '.resource-tree:not([hidden]) .resource-tree__items button[title="reviews/multi-window.html"]';
  await until(`document.querySelector(${JSON.stringify(treeFile)})`);await click(treeFile);
  await until(`document.querySelector(${JSON.stringify(passive)})`);
  await click('[data-ui-action="reader.controls.toggle-tree"]');
  await click('.local-agent__transcript a[href^="workspace://"]');await until(`document.querySelector(${JSON.stringify(passive)})`);
  assert.equal(await evaluate(`document.querySelector(${JSON.stringify(passive)}).getAttribute('sandbox')`),'');
  assert.equal(await frameContent(passive,`document.body.innerText.trim()`),'请启用 JavaScript 体验拖动。');
  assert.equal(await evaluate(`document.querySelectorAll('.reader-tab').length`),3);
  await click('[data-ui-action="reader.controls.toggle"]');
  const output='.achbit-gui-context-panel [data-ui-action="conversation.artifacts.open"]';
  await until(`document.querySelector(${JSON.stringify(output)})?.getBoundingClientRect().width > 0`);
  await click(output);await waitForVersion('review-v2');assert.equal(await evaluate(`document.querySelectorAll('.reader-tab').length`),3);
  const beforeFailure=await evaluate('window.artifactOpening.fileReads.length');
  await click(link('missing-bytes'));await until(`document.querySelector(${JSON.stringify(active+' [role=alert]')})?.textContent.includes('test_archive_unavailable')`);
  assert.equal(await evaluate('window.artifactOpening.fileReads.length'),beforeFailure);
  const evidence=await evaluate(`({archiveReads:window.artifactOpening.reads,fileReads:window.artifactOpening.fileReads,tabs:document.querySelectorAll('.reader-tab').length})`);
  await record('artifact-delivery-versions-and-file',{...evidence,isolation,retainedV1Count:1,failedArchiveHadNoFileFallback:true},true);
  await navigate('reader-workbench',{artifactOpening:'scope-zip'});
  const unscoped = '[data-unscoped-artifact]';
  await until(`document.querySelector('${unscoped}')?.textContent.includes('无来源')`);
  assert.equal(await evaluate(`document.querySelector('${unscoped} a, ${unscoped} [role=link]') === null`),true);
  await until(`document.querySelector(${JSON.stringify(link('session:qa:attempt:zip:bn'))})?.textContent.includes('新到的归档')`);
  // Tab order and Enter must work even though application references deliberately have no native href.
  await evaluate(`document.querySelector(${JSON.stringify(link('Neighbour'))}).focus()`);
  await key('Tab','Tab',8);
  assert.equal(await evaluate(`document.activeElement === document.querySelector(${JSON.stringify(link('session:qa:attempt:zip:bn'))})`),true);
  await key('Enter');
  await until('window.readerWorkbench.folders.length === 1');
  await click(link('Neighbour'));
  await until("document.body.textContent.includes('此引用的产物不可用')");
  const boundary = await evaluate('({paths:window.readerWorkbench.folders,canonical:window.artifactOpening.canonical,reads:window.artifactOpening.reads,external:window.readerWorkbench.external,lookups:window.artifactOpening.refreshes})');
  assert.deepEqual(boundary.paths,[boundary.canonical]);
  assert.deepEqual(boundary.external,[]); assert.deepEqual(boundary.reads,[]);
  assert.deepEqual(boundary.lookups,Array(2).fill('/api/conversation/sessions/session%3Areader-workbench/projection'));
  await evaluate('window.artifactOpening.delayNextRefresh()');
  await click(link('session:qa:attempt:zip:bn'));
  await until('window.artifactOpening.refreshes.length === 3');
  await evaluate('window.artifactOpening.switchAway()');
  await until(`!document.querySelector(${JSON.stringify(link('session:qa:attempt:zip:bn'))})?.getBoundingClientRect().width`);
  await evaluate('window.artifactOpening.finishRefresh()'); await frame();
  assert.deepEqual(await evaluate('window.readerWorkbench.folders'),[boundary.canonical]);
  assert.deepEqual(await evaluate('window.readerWorkbench.external'),[]);
  await record('artifact-link-owned-refresh-and-missing',{unscopedInert:true,shiftTabEnter:true,sameSessionRefreshes:3,foreignPathOpened:false,lateResponseIgnored:true},true);
  for (const mode of ['binary','mac-installer','windows-zip','mac-zip','linux-zip']) await checkBinaryOpening({navigate,click,until,evaluate,record,cmd}, mode);
}

async function checkBinaryOpening({navigate,click,until,evaluate,record,cmd}, mode) {
  const installer = mode === 'mac-installer', zip = mode.endsWith('-zip');
  const name = installer ? 'Achbit.pkg' : zip ? 'T-052 PC0.zip' : 'game.APK';
  const id = installer ? 'installer' : zip ? 'session:qa:attempt:zip:bn' : 'apk';
  await navigate('reader-workbench',{artifactOpening:mode});
  const anchor = id => `.local-agent__transcript a[data-artifact-link="artifact://artifact:${id}"]`;
  const output = '.achbit-gui-context-panel [data-ui-action="conversation.artifacts.open"]';
  const clicks = 'window.readerWorkbench.folders', reads = 'window.artifactOpening';
  const tabs = 'document.querySelectorAll(".reader-tab").length';
  await until(`document.querySelector(${JSON.stringify(anchor(id))})`);
  assert.equal(await evaluate(`document.querySelector(${JSON.stringify(anchor(id))}).hasAttribute('href')`), false);
  await click(anchor(id)); await until(`${clicks}.length===1`);
  await until(`document.querySelector(${JSON.stringify(output)})?.getBoundingClientRect().width > 0`);
  await click(output); await until(`${clicks}.length===2`);
  assert.equal(await evaluate(tabs),0);
  assert.deepEqual(await evaluate('window.readerWorkbench.external'), [], 'an artifact URI is never opened by the browser or OS');
  await click('[data-ui-action="reader.controls.toggle"]');
  await click('[data-ui-action="reader.controls.toggle-tree"]');
  const row = `.resource-tree:not([hidden]) button[title="build/含 空格 #1/${name}"]`;
  await until(`document.querySelector(${JSON.stringify(row)})`);
  await click(row); await until(`${clicks}.length===3`);
  const expected = await evaluate(`${reads}.canonical`);
  assert.deepEqual(await evaluate(clicks),[expected,expected,expected]);
  assert.deepEqual(await evaluate(`[${tabs},${reads}.reads,${reads}.fileReads,window.readerWorkbench.opened]`),[0,[],[],[]]);
  await click('.local-agent__transcript a[href^="workspace://"]');
  const pane = '.reader-pane:not([hidden])', status = pane+' [role="status"]', act = pane+' .local-agent__resource-body button';
  await until(`document.querySelector(${JSON.stringify(status)})?.textContent.includes('不支持预览')`);
  assert.deepEqual(await evaluate(clicks),[expected,expected,expected],'detecting a binary in Reader must not open Explorer');
  await click(pane+' button[aria-label="重新读取"]');
  await until(`${reads}.fileReads.length===2 && document.querySelector(${JSON.stringify(act)})`);
  assert.equal(await evaluate(`${clicks}.length`),3,'refresh is not a user request to reveal the file');
  await click(act); await until(`${clicks}.length===4`);
  assert.deepEqual(await evaluate(`${reads}.fileReads`),['build/opaque.payload','build/opaque.payload']);
  await click(anchor('deleted'));
  await until(`document.querySelector(${JSON.stringify(act)})?.textContent.includes('下载归档副本')`);
  assert.deepEqual(await evaluate(`${reads}.reads`),[],'show archive action without fetching the bytes');
  const downloads = await mkdtemp(join(tmpdir(),'achbit-archive-download-'));
  try {
    await cmd('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:downloads});
    await click(act); await until(`${reads}.reads.length===1`);
    assert.deepEqual(await evaluate(`${reads}.reads`),['artifact:deleted']);
    let bytes;
    for (let i=0; i<100 && !bytes; i++) {
      try { bytes = await readFile(join(downloads,name)); }
      catch (e) { if (e.code !== 'ENOENT') throw e; await delay(40); }
    }
    const expectedBytes = zip ? await readFile(new URL('./artifact-download.fixture', import.meta.url))
      : Buffer.from(installer ? [120,97,114,33,0,0xff] : [0x50,0x4b,3,4,0,0xff]);
    assert.deepEqual(bytes,expectedBytes,'the named download contains the exact fixed archive bytes');
  } finally {
    await cmd('Browser.setDownloadBehavior',{behavior:'default'});
    await rm(downloads,{recursive:true,force:true});
  }
  assert.equal(await evaluate(`${clicks}.length`),4,'an archive download does not locate a cached copy');
  await record(mode + '-click-reveals-original',
    {entries:['reply','delivery','tree'],path:expected,contentReads:0,tabs:0,archiveRead:'artifact:deleted',downloadName:name},true);
}
