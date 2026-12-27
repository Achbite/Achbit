import assert from 'node:assert/strict';
import test from 'node:test';
import React, { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { history, pause } from './complete-reading-fixture.mjs';
import { installGuiFetch, loadGuiModules, okFixture, overviewFixture } from './gui-projection-contract.mjs';

function parent(id) {
  const view = history(id, 1);
  view.run.status = 'running';
  view.agentChildren = [{ agentSessionId: id + '-child' }];
  view.agentTasks = [{ agentSessionId: id + '-child', childRunId: 'run:1', status: 'running' }];
  return view;
}

// Capture committed effects across SSR renders. A detached HTTP client does not
// release work already being handled by the Host, so requests finish explicitly.
async function rail(t) {
  const [{ useAgentDeliveries }, { useLocalAgentStore }] = await loadGuiModules(t, [
    '/src/components/local-agent/useAgentDeliveries.ts', '/src/state/localAgentStore.ts',
  ]);
  const observe = useLocalAgentStore.getState().observeHistory;
  observe('ready');
  const reads = [];
  installGuiFetch(t, async (url, init) => {
    assert.equal(JSON.parse(init.body).view, 'overview');
    const id = decodeURIComponent(url.pathname.split('/').at(-2));
    const read = Promise.withResolvers();
    reads.push({ id, signal: init.signal, fail: read.reject, finish(label, nested = true) {
      const reply = overviewFixture(parent(id));
      if (nested) reply.overview.memberIds.push(id + '-grandchild');
      reply.overview.childDeliverables = [{ artifactId: 'output', label, sessionId: id + '-child',
        runId: 'run', callId: 'call', recordId: 'record', contentType: 'text/plain', contentMode: 'fixed',
        createdAt: 'at', deliveryId: 'delivery', presentationRunId: 'run', presentedAt: 'at', updatedAt: 'at', sequence: 1 }];
      read.resolve(okFixture(reply));
    } });
    return read.promise;
  });
  const slots = [];
  let cursor, result;
  function Probe({ view }) {
    const internals = React.__CLIENT_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE;
    const previous = internals.H;
    cursor = 0;
    internals.H = { ...previous,
      useRef(initial) { return slots[cursor++] ??= { current: initial }; },
      useState(initial) {
        const slot = slots[cursor++] ??= { value: initial };
        return [slot.value, update => { slot.value = typeof update === 'function' ? update(slot.value) : update; }];
      },
      useEffect(effect, deps) {
        const slot = slots[cursor++] ??= {};
        if (slot.deps && deps.every((value, i) => Object.is(value, slot.deps[i]))) return;
        slot.cleanup?.();
        slot.deps = deps;
        slot.cleanup = effect();
      },
    };
    try { result = useAgentDeliveries(view); } finally { internals.H = previous; }
    return null;
  }
  const close = () => slots.forEach(slot => slot.cleanup?.());
  t.after(close);
  return { reads, observe, close, render(view) {
    renderToStaticMarkup(createElement(Probe, { view }));
    return result;
  } };
}

test('child output changes queue one fresh overview while the Host still owns the previous read', async t => {
  const { reads, observe, render } = await rail(t);
  const root = parent('a');
  render(root);
  for (let i = 0; i < 32; ++i) { observe('change', 'a-child'); render(root); }
  assert.equal(reads.length, 1);
  assert.equal(reads[0].signal.aborted, false);
  reads[0].finish('obsolete');
  await pause();
  assert.deepEqual(render(root).artifacts, []);
  assert.equal(reads.length, 2);
  reads[1].finish('latest', false);
  await pause();
  assert.equal(render(root).artifacts[0].label, 'latest');
  observe('change', 'unrelated');
  render(root);
  assert.equal(reads.length, 2);
  observe('change', 'a-grandchild');
  render(root);
  assert.equal(reads.length, 2, 'a descendant absent from the latest overview no longer triggers reads');
});

test('new descendants and reconnect invalidate pending outputs, while switching or closing retires the reader', async t => {
  const { reads, observe, render, close } = await rail(t);
  const a = parent('a'), b = parent('b');
  render(a);
  observe('change', 'a-grandchild');
  reads[0].finish('before the grandchild changed');
  await pause();
  assert.deepEqual(render(a).artifacts, []);
  assert.equal(reads.length, 2);
  observe('closed'); observe('ready');
  render(a);
  reads[1].fail(new Error('stale error'));
  await pause();
  assert.equal(render(a).error, undefined);
  assert.equal(reads.length, 3);
  render(b);
  assert.equal(reads[2].signal.aborted, true);
  assert.equal(reads[3].id, 'b');
  reads[2].finish('wrong parent');
  reads[3].fail(new Error('overview unavailable'));
  await pause();
  assert.equal(render(b).error, 'overview unavailable');
  observe('change', 'b-child');
  render(b);
  reads[4].finish('recovered');
  await pause();
  assert.equal(render(b).artifacts[0].label, 'recovered');
  observe('change', 'b-child');
  render(b);
  close();
  assert.equal(reads[5].signal.aborted, true);
  reads[5].finish('late');
  await pause();
  assert.equal(reads.length, 6);
});

test('changes to membership during a read use the latest parent and maintain the settled cache', async t => {
  const { reads, observe, render } = await rail(t);
  const running = parent('a'), settled = parent('a');
  settled.run.status = 'completed';
  settled.agentTasks[0].status = 'completed';
  render(running);
  render(settled);
  assert.equal(reads.length, 1);
  reads[0].finish('earlier');
  await pause();
  assert.equal(reads.length, 2);
  reads[1].finish('current');
  await pause();
  assert.equal(render(settled).artifacts[0].label, 'current');
  observe('change', 'a-grandchild');
  render(settled);
  reads[2].finish('updated');
  await pause();
  assert.equal(render(settled).artifacts[0].label, 'updated');
  render(null);
  render(settled);
  await pause();
  assert.equal(render(settled).artifacts[0].label, 'updated');
  assert.equal(reads.length, 3, 'the change that started an overview is already covered by it');
});
