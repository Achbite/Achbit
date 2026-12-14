import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModules } from './gui-projection-contract.mjs';

test('large code preserves all source and parser state across visible ranges', async t => {
  const [{ codeRanges }, { loadCodeHighlighter }] = await loadGuiModules(t, [
    '/src/components/local-agent/CodeSource.tsx', '/src/components/local-agent/codeLanguage.ts',
  ]);
  const code = '/*\n' + '中文 📝 多行注释\r\n'.repeat(182) + '*/\nconst value = "' + 'x'.repeat(50000) + '";\n';
  const ranges = codeRanges(code);
  const highlight = await loadCodeHighlighter(code, 'js');
  const rendered = ranges.map(({ start, end }) => highlight(start, end));
  assert.equal(rendered.flat().map(span => span.text).join(''), code);
  assert.ok(rendered[1].some(span => span.className?.includes('tok-comment')));
  assert.ok(rendered.at(-2).some(span => span.className?.includes('tok-string')));
  assert.ok(ranges.every(({ start, end }) => code.slice(start, end).isWellFormed()));
});

test('unknown language keeps the full immutable source including surrogate pairs and trailing spaces', async t => {
  const [{ codeRanges }, { loadCodeHighlighter }] = await loadGuiModules(t, [
    '/src/components/local-agent/CodeSource.tsx', '/src/components/local-agent/codeLanguage.ts',
  ]);
  const code = 'A' + '🧪'.repeat(25000) + '  \r\n';
  const ranges = codeRanges(code);
  assert.ok(ranges.length > 1);
  assert.equal(ranges.map(({ start, end }) => code.slice(start, end)).join(''), code);
  assert.ok(ranges.every(({ start, end }) => code.slice(start, end).isWellFormed()));
  assert.equal(await loadCodeHighlighter(code, 'nonexistent-language-078'), null);
});

test('leaving a long source releases the pending parse and a new read still reaches the last line', async t => {
  const [{ loadCodeHighlighter }] = await loadGuiModules(t, ['/src/components/local-agent/codeLanguage.ts']);
  const last = 'const finalValue = 42;\n';
  const source = 'const answer = 42;\n'.repeat(20_000) + last;
  await loadCodeHighlighter(last, 'js');
  const controller = new AbortController();
  const pending = loadCodeHighlighter(source, 'js', controller.signal);
  setTimeout(() => controller.abort(), 0);
  await assert.rejects(pending, { name: 'AbortError' });
  const highlight = await loadCodeHighlighter(source, 'js');
  const tail = highlight(source.length - last.length, source.length);
  assert.equal(tail.map(token => token.text).join(''), last);
  assert.ok(tail.some(token => token.className?.includes('tok-keyword')));
});
