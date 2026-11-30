import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModules } from './gui-projection-contract.mjs';

// TCR: T-054 / R11. Manual documents follow the panel, not a scaled desktop canvas.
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
