import assert from 'node:assert/strict';
import test from 'node:test';
import { history } from './complete-reading-fixture.mjs';
import { installGuiFetch, loadGuiModules, okFixture } from './gui-projection-contract.mjs';

const projectId = 'project:work';
const parent = 'session:parent', child = 'session:child', other = 'session:other';
const summary = id => ({ id, title: id, createdAt: '1', updatedAt: '1', workspaceBindings: [] });
const catalog = (...ids) => ({
  projects: [summary(projectId)],
  sessions: ids.map(id => ({ ...summary(id), projectId })),
});
const input = sessionId => ({ sessionId, commandId: 'send:' + sessionId, text: 'pending' });
const catalogPath = '/api/conversation/catalog';

async function openStore(t, current, ids = [parent, child, other]) {
  const [{ useLocalAgentStore: store }, { useSettingsStore }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/state/settingsStore.ts',
  ]);
  useSettingsStore.setState({ storePath: '/fixture/settings.json' });
  store.setState({ catalog: catalog(...ids), catalogStatus: 'ready', sessionId: current, localInputs: ids.map(input) });
  return store;
}

function view(store) {
  const state = store.getState();
  return {
    selected: state.sessionId,
    draft: state.draftProjectId,
    listed: state.catalog.sessions.map(item => item.id),
    pending: state.localInputs.map(item => item.sessionId),
    busy: state.catalogBusy,
    error: state.error,
  };
}

test('reversed delete replies cannot restore a removed chat or unlock an outstanding write', async t => {
  const store = await openStore(t, other);
  const delayed = Promise.withResolvers();
  let reads = 0;
  installGuiFetch(t, (url, init) => {
    if (url.pathname === catalogPath) {
      reads++;
      return okFixture(catalog(other));
    }
    assert.equal(init.method, 'DELETE');
    return url.pathname.endsWith(encodeURIComponent(parent)) ? delayed.promise : okFixture(catalog(other));
  });
  const first = store.getState().deleteSession(parent);
  await store.getState().deleteSession(child);
  const stillBusy = store.getState().catalogBusy;
  delayed.resolve(okFixture(catalog(child, other)));
  await first;
  assert.deepEqual(view(store), {
    selected: other, draft: null, listed: [other], pending: [other], busy: false, error: null,
  });
  assert.equal(stillBusy, true);
  assert.equal(reads, 1);
});

test('a family deletion opens a project draft if the selected child disappears', async t => {
  const store = await openStore(t, child);
  const requests = [];
  installGuiFetch(t, (_url, init) => {
    requests.push(init.method);
    return okFixture(catalog(other));
  });
  await store.getState().deleteSession(parent);
  assert.deepEqual(view(store), {
    selected: null, draft: projectId, listed: [other], pending: [other], busy: false, error: null,
  });
  assert.deepEqual(requests, ['DELETE']);
});

test('a lost guarded delete reply refreshes the family and keeps the original failure', async t => {
  const store = await openStore(t, child);
  const requests = [];
  installGuiFetch(t, (url, init) => {
    requests.push([init.method ?? 'GET', url.pathname, url.searchParams.get('inactivePreview')]);
    if (url.pathname === catalogPath) return okFixture(catalog(other));
    return Response.json({ ok: false, error: 'session_not_found', message: 'creation missing' }, { status: 404 });
  });
  await assert.rejects(store.getState().deleteSession(parent, undefined, 'guard:only'),
    { code: 'session_not_found', status: 404, message: 'session_not_found:creation missing' });
  assert.deepEqual(requests, [
    ['DELETE', '/api/conversation/storage/sessions/session%3Aparent/inactive', 'guard:only'],
    ['GET', catalogPath, null],
  ]);
  assert.deepEqual(view(store), {
    selected: null, draft: projectId, listed: [other], pending: [other], busy: false,
    error: 'session_not_found:creation missing',
  });
});

test('uncertain deletion cannot discard a surviving chat or hide a failed catalog read', async t => {
  const store = await openStore(t, parent);
  const failure = new Error('delete interrupted');
  let reads = 0;
  installGuiFetch(t, url => {
    if (url.pathname !== catalogPath) throw failure;
    if (++reads === 2) throw new Error('catalog offline');
    return okFixture(catalog(parent, child, other));
  });
  const before = view(store);
  await assert.rejects(store.getState().deleteSession(parent), error => error === failure);
  assert.deepEqual(view(store), { ...before, error: failure.message });
  await assert.rejects(store.getState().deleteSession(parent), error => error === failure);
  assert.equal(store.getState().catalogStatus, 'error');
  assert.equal(store.getState().error, 'delete interrupted\nconversation_catalog_refresh_failed:catalog offline');
  assert.equal(store.getState().catalogBusy, false);
  await store.getState().refreshCatalog();
  assert.equal(store.getState().catalogStatus, 'ready');
});

test('archived deletion does not reset a draft opened while waiting for the reply', async t => {
  const store = await openStore(t, other, [other]);
  const delayed = Promise.withResolvers();
  installGuiFetch(t, () => delayed.promise);
  const removal = store.getState().deleteSession(parent, 'archived');
  store.getState().startNewSession(projectId);
  store.setState({ localInputs: [input(other), input(null)] });
  delayed.resolve(okFixture(catalog(other)));
  await removal;
  assert.deepEqual(view(store), {
    selected: null, draft: projectId, listed: [other], pending: [other, null], busy: false, error: null,
  });
});

test('a late deletion cannot discard a replacement with the same id seen in a newer catalog', async t => {
  const markers = markerStorage(t);
  const store = await openStore(t, other, [parent, other]);
  const replacement = catalog(parent, other);
  replacement.sessions[0].createdAt = '2';
  const delayed = Promise.withResolvers();
  installGuiFetch(t, url => url.pathname === catalogPath ? okFixture(replacement) : delayed.promise);
  const removal = store.getState().deleteSession(parent);
  await store.getState().refreshCatalog();
  const replacementInput = { ...input(parent), commandId: 'send:replacement' };
  readTurn(store, parent, 0);
  store.setState({ sessionId: parent, localInputs: [replacementInput, input(other)] });
  delayed.resolve(okFixture(catalog(other)));
  await removal;
  assert.deepEqual(store.getState().catalog, replacement);
  assert.equal(store.getState().sessionId, parent);
  assert.deepEqual(store.getState().localInputs, [replacementInput, input(other)]);
  assert.equal(markers()[parent], 'run:0:completed');
});

test('a burst of deletes and a rename performs one final read regardless of reply order', { timeout: 15000 }, async t => {
  const targets = Array.from({ length: 128 }, (_, index) => 'session:' + index);
  const store = await openStore(t, other, [...targets, other]);
  const delayed = Promise.withResolvers();
  const final = catalog(other);
  final.sessions[0].title = 'renamed';
  let reads = 0;
  installGuiFetch(t, (url, init) => {
    if (url.pathname === catalogPath) { reads++; return okFixture(final); }
    if (init.method === 'PATCH') return delayed.promise;
    return okFixture(catalog(other));
  });
  const rename = store.getState().updateSession(other, { title: 'renamed' });
  await Promise.all(targets.map(id => store.getState().deleteSession(id)));
  const stillBusy = store.getState().catalogBusy;
  delayed.resolve(okFixture(catalog(...targets, other)));
  await rename;
  assert.equal(stillBusy, true);
  assert.deepEqual(store.getState().catalog, final);
  assert.deepEqual(store.getState().localInputs, [input(other)]);
  assert.equal(reads, 1);
});

test('directory action completion and a stale catalog failure cannot mask a pending deletion', async t => {
  const store = await openStore(t, other);
  const deletion = Promise.withResolvers();
  const stale = Promise.withResolvers();
  installGuiFetch(t, url => {
    if (url.pathname === catalogPath) return stale.promise;
    if (url.pathname.endsWith('/directory-indexes')) throw new Error('unavailable directory');
    return deletion.promise;
  });
  const read = store.getState().refreshCatalog();
  const removal = store.getState().deleteSession(parent);
  await assert.rejects(store.getState().attachSessionDirectory('/fixture'), /unavailable directory/);
  const stillBusy = store.getState().catalogBusy;
  deletion.resolve(okFixture(catalog(other)));
  await removal;
  stale.reject(new Error('old catalog failure'));
  await read;
  assert.equal(stillBusy, true);
  assert.deepEqual(view(store), {
    selected: other, draft: null, listed: [other], pending: [other], busy: false, error: 'unavailable directory',
  });
});

test('later writes supersede a delayed reconciliation read and the original failure still rejects', { timeout: 15000 }, async t => {
  const store = await openStore(t, other);
  const recovery = Promise.withResolvers();
  const reading = Promise.withResolvers();
  installGuiFetch(t, url => {
    if (url.pathname === catalogPath) { reading.resolve(); return recovery.promise; }
    if (url.pathname.endsWith(encodeURIComponent(parent))) throw new Error('reply lost');
    return okFixture(catalog(other));
  });
  const failure = assert.rejects(store.getState().deleteSession(parent), /reply lost/);
  await reading.promise;
  await store.getState().deleteSession(child);
  const stillBusy = store.getState().catalogBusy;
  recovery.resolve(okFixture(catalog(child, other)));
  await failure;
  assert.equal(stillBusy, true);
  assert.deepEqual(view(store), {
    selected: other, draft: null, listed: [other], pending: [other], busy: false, error: 'reply lost',
  });
});

test('a failed recovery read can be retried without another delete even after the project vanished', async t => {
  const store = await openStore(t, parent);
  let reads = 0;
  const requests = [];
  installGuiFetch(t, (url, init) => {
    requests.push(init.method ?? 'GET');
    if (url.pathname !== catalogPath) throw new Error('connection dropped');
    if (++reads === 1) throw new Error('offline');
    return okFixture({ projects: [], sessions: [summary(other)] });
  });
  await assert.rejects(store.getState().deleteSession(parent), /connection dropped/);
  assert.equal(store.getState().sessionId, parent);
  await store.getState().refreshCatalog();
  assert.deepEqual(requests, ['DELETE', 'GET', 'GET']);
  assert.deepEqual(view(store), {
    selected: null, draft: null, listed: [other], pending: [other], busy: false,
    error: 'connection dropped\nconversation_catalog_refresh_failed:offline',
  });
});

test('a folder project is selectable when creation finishes ahead of a slow deletion', async t => {
  const store = await openStore(t, other);
  const delayed = Promise.withResolvers();
  const current = catalog(other);
  current.projects.push(summary('project:created'));
  installGuiFetch(t, (_url, init) => init.method === 'DELETE' ? delayed.promise : okFixture(current));
  const removal = store.getState().deleteSession(parent);
  await store.getState().createProject('created', ['/fixture/created']);
  const created = store.getState().catalog.projects.find(item => item.id === 'project:created');
  if (created) store.getState().startNewSession(created.id);
  delayed.resolve(okFixture(catalog(other)));
  await removal;
  assert.deepEqual(store.getState().catalog, current);
  assert.equal(store.getState().draftProjectId, 'project:created');
});

test('a restarting Host owns its catalog and busy state despite late reads and writes from the old process',
  { timeout: 15000 }, async t => {
    const store = await openStore(t, null, [parent]);
    const oldRead = Promise.withResolvers(), oldWrite = Promise.withResolvers(), currentRead = Promise.withResolvers();
    const ready = Promise.withResolvers();
    const replacement = catalog(parent);
    replacement.sessions[0].createdAt = '2';
    let reads = 0;
    installGuiFetch(t, (url, init) => {
      if (url.pathname === catalogPath) return ++reads === 1 ? oldRead.promise : currentRead.promise;
      if (init.method === 'DELETE') return oldWrite.promise;
      if (url.pathname.endsWith('/plugins')) return okFixture({ revision: 'catalog:new', plugins: [] });
      if (url.pathname.endsWith('/profiles')) return okFixture({ profiles: [] });
      if (url.pathname.endsWith('/statuses')) return okFixture([]);
      throw new Error('unexpected route ' + url.pathname);
    });
    const read = store.getState().refreshCatalog();
    const removal = store.getState().deleteSession(parent);
    const startup = store.getState().initialize(ready.promise);
    oldRead.resolve(okFixture(catalog(child)));
    await read;
    currentRead.resolve(okFixture(replacement));
    ready.resolve();
    await startup;
    const readyState = view(store);
    oldWrite.resolve(okFixture(catalog()));
    await assert.rejects(removal, /host_instance_replaced/);
    assert.deepEqual(readyState, {
      selected: null, draft: null, listed: [parent], pending: [], busy: false, error: null,
    });
    assert.deepEqual(store.getState().catalog, replacement);
    assert.deepEqual(view(store), readyState);
    assert.equal(reads, 2);
  });

test('retrying catalog observation in one window does not disconnect a second store', async t => {
  const [{ createLocalAgentStore }] = await loadGuiModules(t, ['/src/state/localAgentStore.ts']);
  const [first, second] = [createLocalAgentStore(), createLocalAgentStore()];
  const signals = [];
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/conversation/catalog/events');
    signals.push(init.signal);
    return new Response('temporarily offline', { status: 503 });
  });
  t.after(first.getState().watchCatalog());
  t.after(second.getState().watchCatalog());
  first.getState().retryCatalogWatch();
  assert.deepEqual(signals.map(signal => signal.aborted), [true, false, false]);
  second.getState().retryCatalogWatch();
  assert.deepEqual(signals.map(signal => signal.aborted), [true, true, false, false]);
});

test('recreating a session releases its pending command without joining or unlocking a new one', async t => {
  const store = await openStore(t, parent, [parent]);
  const previous = Promise.withResolvers(), replacement = Promise.withResolvers();
  const next = catalog(parent);
  next.sessions[0].createdAt = '2';
  const commandIds = [];
  installGuiFetch(t, (url, init) => {
    if (url.pathname === catalogPath) return okFixture(next);
    commandIds.push(JSON.parse(init.body).commandId);
    return commandIds.length === 1 ? previous.promise : replacement.promise;
  });
  const original = assert.rejects(store.getState().setPermissions([]), /first request/);
  await store.getState().refreshCatalog();
  const busyAfterReplacement = store.getState().submitting;
  const retry = store.getState().setPermissions([]).catch(error => error.message);
  previous.reject(new Error('first request'));
  await original;
  const busyDuringRetry = store.getState().submitting;
  if (commandIds.length === 2) replacement.reject(new Error('second request'));
  const reason = await retry;
  assert.deepEqual({ busyAfterReplacement, busyDuringRetry, busyAfterRetry: store.getState().submitting, reason },
    { busyAfterReplacement: false, busyDuringRetry: true, busyAfterRetry: false, reason: 'second request' });
  assert.equal(new Set(commandIds).size, 2);
});

test('late directory changes cannot return a retired projection or error to a recreated session', async t => {
  const store = await openStore(t, parent, [parent]);
  const previous = history(parent, 1);
  store.setState({ projection: previous });
  const next = catalog(parent);
  next.sessions[0].createdAt = '2';
  const attachment = Promise.withResolvers(), detachment = Promise.withResolvers();
  installGuiFetch(t, (url, init) => {
    if (url.pathname === catalogPath) return okFixture(next);
    return init.method === 'POST' ? attachment.promise : detachment.promise;
  });
  const attach = assert.rejects(store.getState().attachSessionDirectory('/fixture'), /conversation_session_changed/);
  const detach = assert.rejects(store.getState().detachSessionDirectory('workspace:old'), /old directory/);
  await store.getState().refreshCatalog();
  attachment.resolve(okFixture(previous));
  detachment.reject(new Error('old directory'));
  await Promise.all([attach, detach]);
  const { projection, error, catalogBusy } = store.getState();
  assert.deepEqual({ projection, error, catalogBusy },
    { projection: null, error: 'conversation_session_not_found', catalogBusy: false });
});

test('workspace actions never apply an old management read to a recreated project', async t => {
  const store = await openStore(t, null, [parent]);
  const first = catalog(parent);
  const folder = { workspaceId: 'folder:old', displayName: 'old' };
  first.projects[0].workspaceBindings.push(folder);
  const management = { ...first, workspaces: [{ ...folder, canonicalRoot: '/old', createdAt: '1' }] };
  const next = catalog(parent);
  next.projects[0].createdAt = '2';
  const delayed = Promise.withResolvers();
  const writes = [];
  installGuiFetch(t, (url, init) => {
    if (url.pathname.endsWith('/catalog/manage')) return delayed.promise.then(() => okFixture(management));
    if (init.method === 'PATCH') writes.push(JSON.parse(init.body));
    return okFixture(next);
  });
  store.setState({ catalog: first });
  const actions = Promise.allSettled([
    store.getState().addProjectWorkspace(projectId, '/new'),
    store.getState().removeProjectWorkspace(projectId, folder.workspaceId),
    store.getState().getProjectWorkspacePaths(projectId),
  ]);
  await store.getState().refreshCatalog();
  delayed.resolve();
  const results = await actions;
  assert.deepEqual(writes, []);
  assert.deepEqual(results.map(result => result.reason?.message), Array(3).fill('conversation_project_changed'));
});

test('workspace actions keep the paths from their project and expose only the managed folder fields', async t => {
  const store = await openStore(t, null, [parent]);
  const current = catalog(parent);
  const folder = { workspaceId: 'folder:old', displayName: 'old' };
  current.projects[0].workspaceBindings.push(folder);
  const path = { ...folder, canonicalRoot: '/old' };
  const writes = [];
  installGuiFetch(t, (url, init) => {
    if (url.pathname.endsWith('/catalog/manage')) return okFixture({ ...current, workspaces: [{ ...path, createdAt: '1' }] });
    writes.push(JSON.parse(init.body));
    return okFixture(current);
  });
  store.setState({ catalog: current });
  assert.deepEqual(await store.getState().getProjectWorkspacePaths(projectId), [path]);
  await store.getState().addProjectWorkspace(projectId, '/new');
  await store.getState().removeProjectWorkspace(projectId, folder.workspaceId);
  assert.deepEqual(writes, [{ workspacePaths: ['/old', '/new'] }, { workspacePaths: [] }]);
});

test('a delayed sidebar refresh cannot hide a recreated background chat behind its old revision', async t => {
  const store = await openStore(t, null, [parent, other]);
  store.setState({ runtimeReady: true });
  const previous = Promise.withResolvers();
  const replacement = catalog(parent, other);
  replacement.sessions[1].createdAt = '2';
  const fresh = history(other, 1);
  let requests = 0;
  installGuiFetch(t, url => {
    if (url.pathname === catalogPath) return okFixture(replacement);
    if (url.pathname.endsWith('/statuses')) return ++requests === 1 ? previous.promise
      : okFixture([{ sessionId: other, revision: fresh.revision, run: null }]);
    if (url.pathname.endsWith('/projection')) return okFixture(fresh);
    throw new Error('unexpected route ' + url.pathname);
  });
  const late = store.getState().refresh();
  await store.getState().refreshCatalog();
  previous.resolve(okFixture([{ sessionId: other, revision: 99, run: null }]));
  await late;
  await store.getState().refresh();
  await store.getState().activateSession(other);
  const { projection, error, sessionStatuses } = store.getState();
  assert.deepEqual([error, projection?.revision, sessionStatuses[other]?.revision], [null, fresh.revision, fresh.revision]);
});

test('only sidebar deletion and explicit cleanup retries opt in to background acceptance', async t => {
  const store = await openStore(t, parent);
  const requests = [];
  const failure = { sessionId: parent, title: 'Parent', message: 'private directory changed' };
  installGuiFetch(t, (url, init) => {
    requests.push([init.method, url.search]);
    if (requests.length === 1) return okFixture({ ...catalog(other), deletionFailures: [failure] });
    return okFixture(requests.length === 2 ? catalog(other) : catalog());
  });
  await store.getState().deleteSession(parent, 'sidebar');
  assert.deepEqual(store.getState().catalog.deletionFailures, [failure]);
  assert.equal(store.getState().sessionId, null);
  await store.getState().deleteSession(parent, 'retryCleanup');
  assert.equal(store.getState().catalog.deletionFailures, undefined);
  await assert.rejects(store.getState().deleteSession(parent, 'retryCleanup'), /session_delete_retry_unavailable/);
  await store.getState().deleteSession(other);
  await store.getState().deleteSession(child, 'archived');
  assert.deepEqual(requests, [
    ['DELETE', '?background=true'], ['DELETE', '?background=true&retryCleanup=true'],
    ['DELETE', ''], ['DELETE', ''],
  ]);
});

function markerStorage(t, initial = {}) {
  const key = 'achbit.gui.read-run-markers';
  const saved = new Map([[key, JSON.stringify(initial)]]);
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: name => saved.get(name) ?? null, setItem: (name, value) => saved.set(name, value),
    removeItem: name => saved.delete(name),
  } });
  t.after(() => {
    if (original) Object.defineProperty(globalThis, 'localStorage', original);
    else delete globalThis.localStorage;
  });
  return () => JSON.parse(saved.get(key) ?? '{}');
}

function readTurn(store, id, turn) {
  store.setState({ sessionId: id, projection: history(id, turn + 1) });
  store.getState().markRunRead(id, `run:${turn}:completed`);
}

test('replacement resets the read marker while renames and archive visibility preserve it', async t => {
  const saved = markerStorage(t);
  const store = await openStore(t, other, [parent, other]);
  store.setState({ catalog: catalog(parent, other) });
  readTurn(store, parent, 2);
  readTurn(store, other, 1);
  const renamed = catalog(parent);
  renamed.sessions[0].title = 'New title';
  store.setState({ catalog: renamed });
  assert.deepEqual(saved(), { [parent]: 'run:2:completed', [other]: 'run:1:completed' });
  const replacement = catalog(parent);
  replacement.sessions[0].createdAt = '2';
  store.setState({ catalog: replacement });
  assert.deepEqual(saved(), { [other]: 'run:1:completed' });
  readTurn(store, parent, 0);
  assert.equal(saved()[parent], 'run:0:completed');
});

test('restoring a visible projection only blocks a read when a newer revision has a different run', async t => {
  const markers = markerStorage(t, { [parent]: 'run:1:completed' });
  const [{ createLocalAgentStore }] = await loadGuiModules(t, ['/src/state/localAgentStore.ts']);
  const store = createLocalAgentStore();
  const status = (turn, revision) => store.setState({ sessionStatuses: {
    [parent]: { sessionId: parent, revision, run: history(parent, turn + 1).run },
  } });
  status(1, history(parent, 2).revision);
  readTurn(store, parent, 0);
  assert.equal(store.getState().readRunMarkers[parent], 'run:1:completed');
  assert.equal(markers()[parent], 'run:1:completed');
  status(2, history(parent, 3).revision + 1);
  readTurn(store, parent, 2);
  assert.equal(markers()[parent], 'run:2:completed', 'a later revision of the same run can still be read');
  readTurn(store, parent, 3);
  assert.equal(markers()[parent], 'run:3:completed', 'a stale status cannot block a later read');
  status(3, history(parent, 4).revision);
  store.getState().markRunRead(parent, 'run:2:completed');
  assert.equal(markers()[parent], 'run:3:completed', 'a delayed visibility event cannot restore an old run');
});

test('read markers follow confirmed deletions and complete status reads, including archived chats', async t => {
  const initial = { [parent]: 'run:1:completed', [other]: 'run:2:failed', [child]: 'run:3:cancelled' };
  const markers = markerStorage(t, initial);
  const store = await openStore(t, null, [parent]);
  let statuses = null, rejectDelete = true;
  installGuiFetch(t, (url, init) => {
    if (url.pathname.endsWith('/statuses')) return okFixture(statuses);
    if (url.pathname === catalogPath) return okFixture(catalog(parent));
    if (init.method === 'DELETE' && !rejectDelete) return okFixture(catalog());
    return new Response('offline', { status: 503 });
  });
  await store.getState().refresh();
  assert.deepEqual(markers(), initial, 'a rejected status snapshot cannot authorize cleanup');
  statuses = [parent, other].map(sessionId => ({ sessionId, revision: 4, run: null }));
  await store.getState().refresh();
  assert.deepEqual(markers(), { [parent]: initial[parent], [other]: initial[other] }, 'retain archived, remove stale');
  await assert.rejects(store.getState().deleteSession(parent, 'sidebar'));
  assert.equal(markers()[parent], initial[parent]);
  rejectDelete = false;
  await store.getState().deleteSession(parent, 'sidebar');
  assert.deepEqual(markers(), { [other]: initial[other] });
  await store.getState().refresh();
  assert.deepEqual(markers(), { [other]: initial[other] }, 'a late status cannot recreate a marker');
  store.setState({ catalog: catalog(other) });
  statuses = [];
  await store.getState().refresh();
  assert.deepEqual(markers(), { [other]: initial[other] }, 'a visible chat can be newer than the response');
  store.setState({ catalog: catalog() });
  await store.getState().refresh();
  assert.deepEqual(markers(), {});
  const projection = history(other, 3);
  projection.run.status = 'failed';
  store.setState({ projection, sessionId: other });
  store.getState().markRunRead(other, initial[other]);
  assert.deepEqual(markers(), { [other]: initial[other] });
  await store.getState().deleteSession(other, 'archived');
  store.getState().markRunRead(other, initial[other]);
  assert.deepEqual(markers(), {}, 'an old visibility listener cannot restore a retired marker');
});

test('catalog rejects malformed background cleanup errors', async t => {
  const [{ decodeCatalog }] = await loadGuiModules(t, ['/src/services/local-agent/catalog.ts']);
  for (const deletionFailures of [null, {}, [{ sessionId: parent, title: 'Parent', message: '' }]]) {
    assert.throws(() => decodeCatalog({ ...catalog(), deletionFailures }), /conversation_catalog_invalid/);
  }
});
