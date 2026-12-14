import assert from 'node:assert/strict';
import test from 'node:test';
import { loadGuiModule } from './gui-projection-contract.mjs';

test('opening and late navigation choose pending documents without losing cancelled or failed replies', async t => {
  const { parseMarkdownDocument, prioritizeMarkdown } = await loadGuiModule(t, '/src/components/local-agent/markdownParseQueue.ts');
  const prior = globalThis.Worker;
  const requests = [];
  let wake;
  globalThis.Worker = class {
    postMessage({ text }) {
      requests.push({ text, respond: this.onmessage, worker: this });
      wake?.();
    }
    terminate() { this.terminated = true; }
  };
  t.after(() => { if (prior) globalThis.Worker = prior; else delete globalThis.Worker; });
  const next = async expected => {
    if (!requests.length) await new Promise(resolve => { wake = resolve; });
    const request = requests.shift();
    assert.equal(request.text, expected);
    return request;
  };
  const schedule = text => {
    const controller = new AbortController();
    const result = parseMarkdownDocument(text, false, controller.signal);
    return { result, controller, prioritize: () => prioritizeMarkdown(controller.signal) };
  };
  const oldest = schedule('oldest'), target = schedule('search'), stale = schedule('stale'), tail = schedule('latest');
  tail.prioritize();
  const first = await next('latest');
  target.prioritize();
  stale.controller.abort();
  await assert.rejects(stale.result, { name: 'AbortError' });
  first.respond({ data: { root: 'end of transcript' } });
  assert.equal(await tail.result, 'end of transcript');
  const search = await next('search');
  assert.equal(search.worker, first.worker);
  target.controller.abort();
  await assert.rejects(target.result, { name: 'AbortError' });
  const remaining = await next('oldest');
  search.respond({ data: { root: 'superseded' } });
  const retry = schedule('another');
  remaining.respond({ data: { error: 'bad markdown' } });
  await assert.rejects(oldest.result, /bad markdown/);
  const last = await next('another');
  last.respond({ data: { root: 'last document' } });
  assert.equal(await retry.result, 'last document');
  assert.ok(search.worker.terminated && last.worker.terminated);
});
