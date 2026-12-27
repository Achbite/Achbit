import assert from 'node:assert/strict';

export async function checkReaderTreeReplay({ navigate, evaluate, until, frame, record }) {
  await navigate('reader-workbench', { treeReplay: '1' });
  const selected = `[...document.querySelectorAll('[role=treeitem][aria-current=true]')].map(row => row.textContent.trim())`;
  const count = 12;
  const rounds = 20;
  for (let i = 0; i < rounds; i++) {
    const delayed = i % 2 === 1;
    const generation = await evaluate(`treeReplay.start(${count}, ${delayed})`);
    if (delayed) {
      await until(`treeReplay.pending() >= ${count}`);
      await evaluate(`treeReplay.resume(${count})`);
    }
    await until(`treeReplay.errors.length || /stale|AbortError/.test(document.body.innerText) ||
      (${selected}.length === ${count} && document.body.innerText.includes('sample_directory_offline'))`);
    await frame();
    const expected = Array.from({ length: count }, (_, index) => 'tree-' + generation + '-' + index + '.md');
    assert.deepEqual(await evaluate(selected), expected, 'reveal each target on the first open');
    const guides = await evaluate(`[...document.querySelectorAll('[role=treeitem]')]
      .filter(row => row.textContent.trim() === '阅读指南-Guide-v2.md').length`);
    assert.equal(guides, count, 'keep the mixed-script filename after reopening each tree');
    assert.doesNotMatch(await evaluate('document.body.innerText'), /stale|AbortError/);
    assert.deepEqual(await evaluate('treeReplay.errors'), []);
    assert.ok(await evaluate("document.body.innerText.includes('sample_directory_offline')"));
  }
  await record('reader-tree-effect-replay', { rounds, concurrent: count, selected: count * rounds }, true);
}
