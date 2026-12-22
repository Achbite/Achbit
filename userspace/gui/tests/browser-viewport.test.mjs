import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModules } from './gui-projection-contract.mjs';

// Actual split/expanded iframe client widths and native page tools are exercised in the Reader browser checks.
test('HTML document frame retains script and origin isolation without imposing desktop dimensions', async t => {
  const [{ HtmlDocumentFrame }] = await loadGuiModules(t, ['/src/components/local-agent/HtmlDocumentFrame.tsx']);
  const html = renderToStaticMarkup(createElement(HtmlDocumentFrame, { title: 'sample', content: '<p>content</p>' }));
  assert.match(html, /sandbox=""/); assert.match(html, /srcDoc="&lt;p&gt;content&lt;\/p&gt;"/i);
  assert.doesNotMatch(html, /1280px|800px|transform:scale|allow-same-origin|allow-scripts/);
});

test('neither language offers a viewport picker in the HTML document toolbar; source and download remain', async t => {
  const [{ DocumentPreview }] = await loadGuiModules(t, ['/src/components/local-agent/DocumentPreview.tsx']);
  for (const [language, source, download] of [['zh-CN','查看源码','下载文档'],['en-US','View source','Download']]) {
    const html = renderToStaticMarkup(createElement(DocumentPreview, { blob: new Blob(['<p>file</p>']), format: 'html', filename: 'sample.html', language }));
    assert.doesNotMatch(html, /<select|<option|Page viewport|页面尺寸|1280 × 800/);
    assert.ok(html.includes(`aria-label="${source}"`) && html.includes(`aria-label="${download}"`));
  }
});

// A workspace file can change after delivery without changing its size.
test('desktop preview actions use the delivered bytes and native download never navigates the WebView', async t => {
  const [{ matchesDelivery }, { DocumentDownload }, { useConversationHost }, { browserAddressLabel }] =
    await loadGuiModules(t, ['ReaderHtmlActions', 'DocumentDownload', 'ConversationHost', 'BrowserChrome']
      .map(name => '/src/components/local-agent/' + name + '.tsx'));
  const first = new Blob(['<p>版本甲</p>'], { type: 'text/html' });
  assert.equal(await matchesDelivery(first, first.slice()), true);
  assert.equal(await matchesDelivery(first, new Blob(['<p>版本乙</p>'])), false);
  assert.equal(await matchesDelivery(first, new Blob([])), false);
  const render = () => renderToStaticMarkup(createElement(DocumentDownload,
    { blob:first, filename:'reviews/index.html', language:'zh-CN' }));
  assert.match(render(), /download="index.html"/);
  const host = useConversationHost();
  const previous = host.saveDocument;
  t.after(() => { host.saveDocument = previous; });
  host.saveDocument = async () => assert.fail('only a click may save a document');
  const desktop = render();
  assert.match(desktop, /<button[^>]*aria-label="下载文档"/);
  assert.doesNotMatch(desktop, /href=|<a\b|blob:/);
  assert.equal(browserAddressLabel({ kind:'page', url:'http://127.0.0.1:41879/?scene=tools#log' }), '127.0.0.1:41879/?scene=tools#log');
});

test('Reader retains the same-page activation when an inactive surface binds or an older page event arrives', async t => {
  const [{ browserLayoutActivation }] = await loadGuiModules(t, ['/src/components/local-agent/nativeBrowserLayout.ts']);
  const page = { previewId: 'p', sessionId: 's', hostInstanceId: 'h', windowLabel: 'main', surface: { activationId: 23, generation: 7 } };
  const request = { ...page, surface: { activationId: 24, generation: 6 } };
  assert.equal(browserLayoutActivation(page, null), 23);
  assert.equal(browserLayoutActivation(page, request), 24);
  assert.equal(browserLayoutActivation(request, page), 24);
  for (const field of ['previewId', 'sessionId', 'hostInstanceId', 'windowLabel']) {
    assert.equal(browserLayoutActivation(page, { ...request, [field]: 'other' }), 23, field);
  }
  assert.deepEqual(page.surface, { activationId: 23, generation: 7 });
});

// Floating chat occludes only its bounds. A modal covers the entire window.
test('native browser keeps the full viewport behind chat and skips hidden tab geometry', async t => {
  const [{ measureBrowserSurface }] = await loadGuiModules(t, ['/src/components/local-agent/nativeBrowserLayout.ts']);
  const elements = [];
  let reads = 0;
  const element = (x,y,width,height,chat=false) => ({
    dataset: chat ? { nativeOverlay:'chat' } : {},
    getBoundingClientRect() { reads++; return { x,y,width,height,top:y,left:x,right:x+width,bottom:y+height }; },
  });
  const globals = {
    window: { innerWidth:1710, innerHeight:986 },
    document:{ querySelectorAll: () => elements },
    getComputedStyle: () => ({ visibility:'visible', display:'flex', opacity:'1', borderTopLeftRadius:'20px' }),
  };
  for (const [key,value] of Object.entries(globals)) {
    const original = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis,key,{ configurable:true,value });
    t.after(() => original ? Object.defineProperty(globalThis,key,original) : delete globalThis[key]);
  }
  const surface = element(296,92,1414,894);
  const full = { x:296, y:92, width:1414, height:894, visible:true, reason:'visible' };
  assert.deepEqual(measureBrowserSurface(surface,true,true), full);
  elements.push(element(1658,934,40,40,true));
  assert.deepEqual(measureBrowserSurface(surface,true,true), { ...full, chat:[1658,934,40,40,20] });
  elements[0] = element(978,354,720,620,true);
  assert.deepEqual(measureBrowserSurface(surface,true,true), { ...full, chat:[978,354,720,620,20] });
  elements.push(element(510,110,180,70));
  assert.equal(measureBrowserSurface(surface,true,true).reason,'covered');
  elements.reverse();
  assert.equal(measureBrowserSurface(surface,true,true).reason,'covered');
  elements.shift();
  const adjacent = measureBrowserSurface(surface,true,false);
  assert.ok(adjacent.visible && (adjacent.x + adjacent.width <= 978 || adjacent.y + adjacent.height <= 354));
  elements.length=0;
  assert.deepEqual(measureBrowserSurface(surface,true,true), full);
  reads = 0;
  for (let i=0; i<100; i++) assert.equal(measureBrowserSurface(surface,false,true).reason,'inactive');
  assert.equal(reads,0);
});
