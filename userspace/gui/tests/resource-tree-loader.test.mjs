import assert from 'node:assert/strict';
import test from 'node:test';
import { asyncDataLoaderFeature, createTree } from '@headless-tree/core';
import { loadGuiModule } from './gui-projection-contract.mjs';

const loader = '/src/components/local-agent/resourceTreeLoader.ts';
const project = name => ({ category: 'project', name, kind: 'directory', resource: { workspaceId: name, logicalPath: '' } });

function mountedTree(t, loadTreeChildren, currentSignal, read) {
  const tree = createTree({
    rootItemId: 'root',
    features: [asyncDataLoaderFeature],
    dataLoader: {
      getItem: id => ({ name: id }),
      getChildrenWithData: id => loadTreeChildren(id, {
        chinese: false, currentSignal, read, project: children => children,
      }),
    },
  });
  tree.setMounted(true);
  t.after(() => tree.setMounted(false));
  return tree;
}

test('first reveal and expansion share the live root after a synchronous effect restart', async t => {
  const { loadTreeChildren } = await loadGuiModule(t, loader);
  const calls = [];
  let owner = new AbortController();
  const tree = mountedTree(t, loadTreeChildren, () => owner.signal, async signal => {
    calls.push(signal);
    await Promise.resolve();
    signal.throwIfAborted();
    return [project('workspace')];
  });
  const expansion = tree.loadChildrenIds('root');
  owner.abort();
  tree.setMounted(false);
  owner = new AbortController();
  tree.setMounted(true);
  const reveal = tree.loadChildrenIds('root');
  const [ids, selected] = await Promise.all([expansion, reveal]);
  assert.deepEqual(ids, selected);
  assert.deepEqual(ids.map(id => tree.getItemInstance(id).getItemData().name), ['workspace']);
  assert.equal(calls.length, 1);
  assert.equal(calls[0], owner.signal);
});

test('withdrawn and unmounted trees cannot publish late successes or errors', async t => {
  const { loadTreeChildren } = await loadGuiModule(t, loader);
  const published = [];
  const results = await Promise.all(Array.from({ length: 1024 }, async (_, index) => {
    const owner = new AbortController();
    const response = Promise.withResolvers();
    const started = Promise.withResolvers();
    let attached = true;
    const result = loadTreeChildren('root', {
      chinese: true,
      currentSignal: () => attached ? owner.signal : undefined,
      read() { started.resolve(); return response.promise; },
      project(children) { published.push(...children); return children; },
    });
    await started.promise;
    if (index % 2) owner.abort();
    else attached = false;
    if (index % 4 < 2) response.reject(new Error('directory unavailable'));
    else response.resolve([project('old')]);
    return result;
  }));
  assert.equal(results.flat().length, 0);
  assert.deepEqual(published, []);
});

test('malformed directory data settles both readers with an error and refresh can recover', async t => {
  const { loadTreeChildren } = await loadGuiModule(t, loader);
  const owner = new AbortController();
  let entries = [{ category: 'project', name: 'missing reference' }];
  const tree = mountedTree(t, loadTreeChildren, () => owner.signal, async () => entries);
  const read = () => tree.loadChildrenIds('root');
  const [expansion, reveal] = await Promise.all([read(), read()]);
  assert.deepEqual(expansion, reveal);
  const row = tree.getItemInstance(reveal[0]).getItemData();
  assert.match(row.error, /TypeError/);
  assert.equal(row.name, row.error);
  entries = [project('recovered')];
  await tree.getRootItem().invalidateChildrenIds(true);
  assert.deepEqual((await read()).map(id => tree.getItemInstance(id).getItemData().name), ['recovered']);
});
