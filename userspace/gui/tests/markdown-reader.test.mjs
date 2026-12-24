import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement as h } from 'react';
import { renderToStaticMarkup as render } from 'react-dom/server';
import { loadGuiModules } from './gui-projection-contract.mjs';

async function markdown(t) {
  const previous = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previous === undefined) delete globalThis.self; else globalThis.self = previous; });
  const [{ MarkdownContent }] = await loadGuiModules(t, ['/src/components/local-agent/BufferedMarkdown.tsx']);
  return (text, documentPreview = true) => h(MarkdownContent, {documentPreview}, text);
}

test('the file reader labels standalone alert markers and keeps the original quote in a cached chat copy', async t => {
  const content = await markdown(t);
  const text = '> [!NOTE]\r\n> **正文**与[链接](guide.md)\r\n>\r\n> 第二段。';
  const chat = render(content(text, false));
  assert.match(chat, /\[!NOTE\]/);
  const reader = render(content(text));
  assert.match(reader, /data-callout="note"/);
  assert.match(reader, /<strong>正文<\/strong>与<a title="guide.md" href="guide.md">链接<\/a>/);
  assert.match(reader, /第二段。/);
  assert.doesNotMatch(reader, /\[!NOTE\]/);
  assert.equal(render(content(text, false)), chat);
  for (const formula of ['$$x^2$$', '$$a\nb$$']) {
    const compact = render(content(formula + '\n\n> [!TIP]\n> After math.\n\n> \\[!TIP]\n> Escaped.'));
    assert.equal(compact.match(/data-callout="tip"/g)?.length, 1);
    assert.match(compact, /\[!TIP\]\nEscaped\./);
  }
  for (const kind of ['TIP', 'IMPORTANT', 'WARNING', 'CAUTION']) {
    const body = render(content(`> [!${kind}]  \n> Read this.`));
    assert.ok(body.includes(`data-callout="${kind.toLowerCase()}"`));
    assert.match(body, /Read this\./);
  }
});

test('localized reader notes preserve the scoped targets for each occurrence of a repeated citation', async t => {
  const content = await markdown(t);
  const text = 'One[^重] two[^重] three[^other].\n\n[^重]: First.\n[^other]: Second.';
  const html = render(content(text));
  assert.match(html, />脚注<\/h2>/);
  const ids = Array.from(html.matchAll(/\bid="([^"]+)"/g), m => m[1]);
  const targets = Array.from(html.matchAll(/href="#([^"]+)"/g), m => decodeURIComponent(m[1]));
  assert.equal(targets.length, 6);
  for (const id of targets) assert.ok(ids.includes(id), id);
  assert.equal(targets[0], targets[1]);
  assert.notEqual(targets[3], targets[4]);
  assert.match(html, /aria-label="返回脚注 1 的第 2 处引用"/);
  assert.match(html, /aria-label="返回脚注 2 的第 1 处引用"/);
  assert.doesNotMatch(render(content(text, false)), /返回脚注/);
});

test('outline labels retain one formula and the image alternative before images load', async t => {
  const content = await markdown(t);
  const text = '# **Proof** $x^2$\n\n## ![流程图](a.png)\n\n## ![流程图](b.png)';
  const reader = render(content(text));
  assert.match(reader, /data-outline-label="Proof x\^2"/);
  assert.equal(reader.match(/data-outline-label="流程图"/g)?.length, 2);
  assert.doesNotMatch(render(content(text, false)), /data-outline-label/);
});

test('reader leaves escaped, inline, unknown and code markers alone', async t => {
  const content = await markdown(t);
  for (const text of ['> \\[!NOTE]\n> escaped', '> &#91;!NOTE]\n> encoded', '> [!NOTE] inline', '> [!NOTE]**inline**',
    '> [!OTHER]\n> test', '> `[!TIP]`\n> test', '```md\n> [!WARNING]\n```', '> text\n> [!TIP]\n> test']) {
    assert.equal(render(content(text)), render(content(text, false)), text);
  }
});
