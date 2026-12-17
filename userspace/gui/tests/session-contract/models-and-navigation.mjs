import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import { DEFAULT_USER_SETTINGS } from '../../../protocol/dist/index.js';
import { loadGuiModelStore, loadGuiModule, loadGuiModules, installGuiFetch } from '../gui-projection-contract.mjs';
import {
  workspaceBinding,
  actorWith,
  fakeRunPreparation,
  emptyKernel,
  providerEvent,
  messageCommand,
  createSession,
  waitForProjection,
  waitUntil,
} from '../../../session-core/tests/local-agent-fixtures.mjs';
import { journalPageResponse } from './journal-page-response.mjs';

test('Session model choices reconcile complete settings and preserve acknowledged values on command failure', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:gui-settings';
  await createSession(journal, sessionId);
  const actor = actorWith(journal, sessionId, { async *stream() { throw new Error('settings must not call Provider'); } }, emptyKernel(), fakeRunPreparation().port, 'gui-settings');
  t.after(() => actor.dispose());
  let commands = 0;
  let failSave = false;
  const profiles = [
    { id: 'profile:one', name: 'My fast model', model: 'configured-model', enabled: true, thinking: 'enabled' },
    { id: 'profile:two', name: 'My other model', model: 'configured-model', enabled: true, thinking: 'enabled' },
    { id: 'profile:off', name: 'No reasoning', model: 'configured-model', enabled: true, thinking: 'disabled' },
  ];
  let defaultProfileId = profiles[0].id;
  installGuiFetch(t, async (url, init) => {
    if (url.pathname === '/api/llm/profiles') {
      if (init.method === 'PATCH') {
        assert.fail('an existing Session publishes both defaults in its own settings command, not a GUI model PATCH');
      }
      return Response.json({ ok: true, data: { profiles, defaultProfileId } });
    }
    if (url.pathname === '/api/user-settings') {
      assert.equal(init.method ?? 'GET', 'GET');
      return Response.json({ ok: true, data: { settings: DEFAULT_USER_SETTINGS, runtimeSettings: DEFAULT_USER_SETTINGS, storePath: 'fixture' } });
    }
    const sessionPath = `/api/conversation/sessions/${encodeURIComponent(sessionId)}`;
    if (url.pathname === `${sessionPath}/commands` && init.method === 'POST') {
      commands += 1;
      if (failSave) {
        return Response.json({ ok: false, error: 'fixture_settings_save_failed' }, { status: 500 });
      }
      const command = JSON.parse(init.body), reply = await actor.submit(command);
      if (reply.status === 'accepted' && command.rememberAsDefault !== false) {
        defaultProfileId = command.settings.profileId;
        const profile = profiles.find(item => item.id === defaultProfileId);
        profile.reasoningEffort = command.settings.reasoningEffortOverride ?? profile.reasoningEffort;
      }
      return Response.json({ ok: true, data: reply });
    }
    if (url.pathname === `${sessionPath}/projection` && (init.method ?? 'GET') === 'GET') {
      return Response.json({ ok: true, data: await actor.snapshot() });
    }
    throw new Error(`unexpected_gui_request:${init.method ?? 'GET'}:${url.pathname}`);
  });
  const store = await loadGuiModelStore(t);
  await store.getState().refreshProfiles();
  store.setState({ sessionId, projection: await actor.snapshot() });
  assert.equal(await store.getState().selectModel('profile:one', 'low'), true);
  assert.equal(commands, 1, 'the complete model choice is one Session command');
  assert.deepEqual(store.getState().projection.modelSettings, { profileId: 'profile:one', reasoningEffortOverride: 'low' });
  assert.equal(await store.getState().selectModel('profile:two', 'medium'), true);
  assert.equal(store.getState().selectedProfileId, 'profile:two');
  assert.equal(store.getState().reasoningEffortOverride, 'medium');
  assert.equal((await actor.snapshot()).modelSettings.profileId, 'profile:two');
  assert.equal(store.getState().defaultProfileId, 'profile:two', 'an explicit successful edit remembers the model before any provider call');
  failSave = true;
  assert.equal(await store.getState().selectModel('profile:two', 'high'), false);
  assert.equal(store.getState().reasoningEffortOverride, 'medium');
  assert.equal((await actor.snapshot()).modelSettings.reasoningEffortOverride, 'medium');
  assert.match(store.getState().error, /fixture_settings_save_failed/);
  assert.equal(store.getState().modelSettingsBusy, false);
  failSave = false;
  assert.equal(await store.getState().selectModel('profile:off', null), true);
  assert.equal(store.getState().reasoningEffortOverride, null);
  assert.equal((await actor.snapshot()).run, null);
  assert.equal(await store.getState().selectModel('profile:one','high',{sessionId}), true);
  assert.equal((await actor.snapshot()).modelSettings.profileId,'profile:one');
  assert.equal(store.getState().selectedProfileId,'profile:one');
  assert.equal(defaultProfileId,'profile:off');
  assert.equal(await store.getState().selectModel('profile:two','high',{sessionId:'other'}),false);
  store.getState().startNewSession();
  assert.equal(store.getState().selectedProfileId, 'profile:off');
  assert.equal(store.getState().reasoningEffortOverride, null);
  assert.equal(profiles[0].reasoningEffort, 'low');
});

test('draft model choices remember per-model effort and preserve saved preferences on failure', async (t) => {
  let profiles = [
    { id: 'profile:one', name: 'One', enabled: true, thinking: 'enabled' },
    { id: 'profile:two', name: 'Two', enabled: true, thinking: 'enabled' },
    { id: 'profile:off', name: 'Off', enabled: true, thinking: 'disabled' },
  ];
  let failSave = false, defaultProfileId = profiles[0].id;
  installGuiFetch(t, async (url, init) => {
    assert.equal(url.pathname, '/api/llm/profiles');
    if (init.method === 'PATCH') {
      if (failSave) return Response.json({ ok: false, error: 'fixture_preference_save_failed' });
      const update = JSON.parse(init.body);
      profiles = profiles.map(item => item.id === update.profile.id ? update.profile : item);
      defaultProfileId = update.defaultProfileId;
    }
    return Response.json({ ok: true, data: { profiles, defaultProfileId } });
  });
  const store = await loadGuiModelStore(t);
  await store.getState().refreshProfiles();
  assert.equal(await store.getState().selectModel('profile:one', 'high'), true);
  assert.equal(profiles[0].reasoningEffort, 'high');
  store.getState().startNewSession();
  assert.equal(store.getState().selectedProfileId, 'profile:one');
  assert.equal(store.getState().reasoningEffortOverride, 'high');
  assert.equal(await store.getState().selectModel('profile:two', 'low'), true);
  store.getState().startNewSession('project:another');
  assert.equal(store.getState().selectedProfileId, 'profile:two');
  assert.equal(store.getState().reasoningEffortOverride, 'low');
  assert.equal(store.getState().profiles.find(profile => profile.id === 'profile:two').reasoningEffort, 'low');
  const reopened = await loadGuiModelStore(t);
  await reopened.getState().refreshProfiles();
  assert.equal(reopened.getState().selectedProfileId, 'profile:two');
  assert.equal(reopened.getState().reasoningEffortOverride, 'low');
  assert.equal(reopened.getState().profiles.find(profile => profile.id === 'profile:one').reasoningEffort, 'high');
  assert.equal(await reopened.getState().selectModel('profile:one', null), true);
  assert.equal(reopened.getState().reasoningEffortOverride, null, 'inheritance remains an absent Session override');
  assert.equal(profiles[0].reasoningEffort, 'high', 'inheriting does not erase the configured Profile effort');
  failSave = true;
  assert.equal(await reopened.getState().selectModel('profile:one', 'max'), false);
  assert.match(reopened.getState().error, /fixture_preference_save_failed/);
  assert.equal(profiles[0].reasoningEffort, 'high');
  assert.equal(reopened.getState().reasoningEffortOverride, null, 'failed explicit selection preserves inheritance');
  assert.equal(reopened.getState().modelSettingsBusy, false);
  failSave = false;
  assert.equal(await reopened.getState().selectModel('profile:off', null), true);
  assert.equal(reopened.getState().reasoningEffortOverride, null);
});

test('composer accepts inherited effort and never enables a new run with a blank level', async (t) => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ useLocalAgentStore: store }, { useAgentComposer }, { default: Selector }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/components/local-agent/useAgentComposer.ts',
    '/src/components/local-agent/SessionModelSelector.tsx',
  ]);
  const previousStorage = globalThis.sessionStorage;
  globalThis.sessionStorage = { getItem: () => JSON.stringify({ draft: 'Continue', pastedTexts: [], pastedImages: [], filesystemPaths: [], pluginSelections: [] }) };
  t.after(() => { if (previousStorage === undefined) delete globalThis.sessionStorage; else globalThis.sessionStorage = previousStorage; });
  const profiles = [
    { id: 'profile:one', name: 'One', enabled: true, thinking: 'enabled', reasoningEffort: 'high' },
    { id: 'profile:two', name: 'Two', enabled: true, thinking: 'enabled' },
    { id: 'profile:off', name: 'Off', enabled: true, thinking: 'disabled' },
  ];
  store.setState({ profiles, defaultProfileId: 'profile:one' });
  store.getState().startNewSession();
  let composer;
  function Probe() { composer = useAgentComposer('zh-CN', () => {}); return null; }
  const render = () => {
    // Zustand's server snapshot is captured by its internal API.
    Object.assign(store.getInitialState(), store.getState());
    renderToStaticMarkup(createElement(Probe));
    return renderToStaticMarkup(createElement(Selector, { language: 'zh-CN', profiles,
      selectedProfileId: composer.selectedProfileId, reasoningEffortOverride: composer.reasoningEffortOverride,
      contextUsage: null, contextCompositions: [], confirmed: composer.modelSelectionConfirmed, onSelect: composer.selectModel }));
  };
  assert.match(render(), /One · 高/);
  assert.equal(composer.canSend, true, 'inherited settings need no per-conversation confirmation');
  store.getState().startNewSession('project:another');
  render();
  assert.equal(composer.canSend, true);
  store.setState({ selectedProfileId: 'profile:one', reasoningEffortOverride: null,
    sessionId: 'session:from-cli', projection: { plans: [], modelSettings: { profileId: 'profile:one', reasoningEffortOverride: null } } });
  assert.match(render(), /One · 高/);
  assert.equal(composer.canSend, true, 'a CLI Session can inherit its configured Profile without a GUI-only confirmation');
  assert.equal(store.getState().reasoningEffortOverride, null, 'rendering must not manufacture a Session override');
  store.setState({ selectedProfileId: 'profile:two', reasoningEffortOverride: null,
    sessionId: 'session:existing', projection: { plans: [], modelSettings: { profileId: 'profile:two', reasoningEffortOverride: null } } });
  assert.match(render(), /Two · 选择强度/);
  assert.equal(composer.canSend, false, 'a saved Session binding with no effort is not an explicit level');
  store.setState({ selectedProfileId: 'profile:off', reasoningEffortOverride: null });
  assert.match(render(), /Off · 不适用/);
  assert.equal(composer.canSend, true);
  const label = renderToStaticMarkup(createElement(Selector, { language: 'en-US', profiles,
    selectedProfileId: 'profile:two', reasoningEffortOverride: null, confirmed: true,
    contextUsage: null, contextCompositions: [], onSelect: async () => {} }));
  assert.match(label, /Two · Choose level/, 'even an inconsistent caller cannot render a blank level');
});

test('viewport hook resumes once on Plan confirmation and preserves later reader input with simulated dimensions', async (t) => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ useLocalAgentStore: store }, { useAgentComposer }, { useConversationViewport }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/components/local-agent/useAgentComposer.ts',
    '/src/components/local-agent/useConversationViewport.ts',
  ]);
  const previousWindow = globalThis.window, previousStorage = globalThis.sessionStorage;
  const frames = new Map(); let frameId = 0;
  globalThis.window = { requestAnimationFrame(fn) { frames.set(++frameId, fn); return frameId; }, cancelAnimationFrame(id) { frames.delete(id); } };
  globalThis.sessionStorage = { getItem: () => null };
  t.after(() => {
    if (previousWindow === undefined) delete globalThis.window; else globalThis.window = previousWindow;
    if (previousStorage === undefined) delete globalThis.sessionStorage; else globalThis.sessionStorage = previousStorage;
  });
  const flush = () => { const pending = [...frames.values()]; frames.clear(); pending.forEach(fn => fn()); };
  let release;
  const reply = new Promise(resolve => { release = resolve; });
  const projection = { sessionId: 'session:confirm', plans: [], pendingPlan: { planId: 'plan:confirm', revision: 1 } };
  store.setState({ sessionId: projection.sessionId, projection, respondPlan: async () => reply });
  Object.assign(store.getInitialState(), store.getState());
  let composer, viewport;
  function Probe() {
    viewport = useConversationViewport({ sessionId: projection.sessionId, loading: false, projection,
      presentationLayoutKey: '', assistantDraftLayoutKey: '', timelineExtentKey: '' });
    composer = useAgentComposer('zh-CN', viewport.setLatestFollowMode);
    return null;
  }
  renderToStaticMarkup(createElement(Probe));
  const body = { scrollTop: 600, scrollHeight: 1600, clientHeight: 500,
    querySelectorAll: () => [], getBoundingClientRect: () => ({ top: 0 }) };
  viewport.bodyRef.current = body;
  viewport.setLatestFollowMode(false);
  const confirmation = composer.submitPlanDecision({ kind: 'confirm' });
  viewport.preserveReadingPosition(); flush();
  assert.equal(body.scrollTop, 1100, 'confirmation resumes from a detached history position before the reply');
  viewport.bodyHandlers.onWheel({ target: body, deltaY: -200 });
  body.scrollTop = 900;
  viewport.bodyHandlers.onScroll({ target: body, currentTarget: body });
  release(); await confirmation;
  body.scrollHeight += 300;
  viewport.preserveReadingPosition(); flush();
  assert.equal(body.scrollTop, 900, 'a late reply and further output do not override subsequent reader intent');
  await composer.submitPlanDecision({ kind: 'cancel' });
  body.scrollHeight += 100;
  viewport.preserveReadingPosition(); flush();
  assert.equal(body.scrollTop, 900, 'cancel does not force latest');
});

test('starting a draft during initialization preserves navigation and still loads usable model configuration', async (t) => {
  let releaseCatalog;
  const catalogReady = new Promise((resolve) => { releaseCatalog = resolve; });
  const catalog = { projects: [{
    id: 'project:boot', title: 'Project', workspaceBindings: [],
    createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z',
  }], sessions: [] };
  const pluginCatalog = { revision: 'plugin-catalog:boot', plugins: [] };
  const profile = { id: 'profile:boot', name: 'My model', model: 'configured-model', enabled: true, thinking: 'enabled' };
  installGuiFetch(t, async (url, init) => {
    assert.equal(init.method ?? 'GET', 'GET');
    if (url.pathname === '/api/conversation/catalog') {
      return Response.json({ ok: true, data: await catalogReady });
    }
    if (url.pathname === '/api/conversation/plugins') {
      return Response.json({ ok: true, data: pluginCatalog });
    }
    if (url.pathname === '/api/llm/profiles') {
      return Response.json({ ok: true, data: { profiles: [profile], defaultProfileId: profile.id } });
    }
    throw new Error(`new draft must not restore a Session:${url.pathname}`);
  });
  const store = await loadGuiModelStore(t);
  const initialization = store.getState().initialize();
  assert.equal(store.getState().loading, true);
  store.getState().startNewSession('project:boot');
  releaseCatalog(catalog);
  await initialization;
  const state = store.getState();
  assert.equal(state.draftProjectId, 'project:boot');
  assert.equal(state.sessionId, null);
  assert.equal(state.projection, null);
  assert.equal(state.loading, false);
  assert.equal(state.error, null);
  assert.deepEqual(state.catalog, catalog);
  assert.deepEqual(state.pluginCatalog, pluginCatalog);
  assert.deepEqual(state.profiles, [profile]);
  assert.equal(state.defaultProfileId, profile.id);
  assert.equal(state.selectedProfileId, profile.id);
});


test('independent views own navigation, errors and pending commands separately', async (t) => {
  const { createLocalAgentStore } = await loadGuiModule(t, '/src/state/localAgentStore.ts');
  const first = createLocalAgentStore();
  const second = createLocalAgentStore();
  first.setState({ sessionId: 'session:one', error: 'old failure', submitting: true });
  second.setState({ sessionId: 'session:two', error: null, submitting: false });
  first.getState().startNewSession();
  assert.equal(first.getState().sessionId, null);
  assert.equal(first.getState().submitting, false);
  assert.equal(second.getState().sessionId, 'session:two');
  assert.equal(second.getState().error, null);
  second.setState({ submitting: true });
  assert.equal(first.getState().submitting, false);
});


test('opening shows the canonical committed messages and clears the page on navigation or failure', async (t) => {
  const sessionId = 'session:opening-history';
  const journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId, [workspaceBinding]);
  const reply = 'An answer from the journal.';
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    yield providerEvent(request.requestId, 'assistant.message', { messageId: 'message:opening', content: reply });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), fakeRunPreparation().port, 'opening-history');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:open', 'A saved question.'));
  const projection = await waitForProjection(actor, value => value.run?.status === 'completed');
  const store = await loadGuiModelStore(t);
  store.setState({ catalog: { projects: [], sessions: [{ id: sessionId }] } });
  let response = projection;
  let reads = 0;
  installGuiFetch(t, async url => {
    assert.ok(url.pathname.endsWith('/projection'));
    reads++;
    return Response.json({ok:true,data:response});
  });
  for (const [data, error] of [[projection, null], [{...projection,messages:null}, /conversation_projection_invalid/],
    [{...projection,sessionId:'another'}, /session_projection_identity_mismatch/], [projection, null]]) {
    response = data;
    store.getState().observeHistory('closed');
    await store.getState().activateSession(sessionId);
    if (error) { assert.match(store.getState().error,error); assert.equal(store.getState().projection,null); }
    else assert.deepEqual(store.getState().projection.messages,projection.messages);
    store.getState().startNewSession();
    assert.equal(store.getState().projection,null);assert.equal(store.getState().sessionId,null);
  }
  assert.equal(reads,4);
});

test('cached navigation displays immediately and another session read cannot block it', async (t) => {
  const journal = new InMemoryCommandJournal();
  const actors = [];
  const projections = {};
  for (const id of ['one', 'two']) {
    const sessionId = `session:${id}`;
    await createSession(journal, sessionId, [workspaceBinding]);
    const actor = actorWith(journal, sessionId, { async *stream() {} }, emptyKernel(), fakeRunPreparation().port, id);
    actors.push(actor);
    projections[sessionId] = await actor.snapshot();
  }
  t.after(() => Promise.all(actors.map((actor) => actor.dispose())));
  const store = await loadGuiModelStore(t);
  store.setState({ catalog: { projects: [], sessions: Object.keys(projections).map((id) => ({ id })) } });
  let releaseSlow;
  let slowId;
  const slow = new Promise((resolve) => { releaseSlow = resolve; });
  let requests = 0;
  let readSignal;
  installGuiFetch(t, async (url, init) => {
    if (url.pathname === '/api/conversation/statuses') return Response.json({ ok: true, data: Object.values(projections).map((p) => ({ sessionId: p.sessionId, revision: p.revision, run: p.run })) });
    const id = decodeURIComponent(url.pathname.split('/')[4]);
    assert.ok(projections[id]);
    assert.ok(url.pathname.endsWith('/projection'));
    requests++; if(id===slowId){readSignal=init.signal;await slow;}
    return Response.json({ok:true,data:projections[id]});
  });
  await store.getState().activateSession('session:one');
  const cached = store.getState().projection;
  slowId = 'session:two';
  const openingTwo = store.getState().activateSession('session:two');
  await waitUntil(() => readSignal !== undefined);
  const openingOne = store.getState().activateSession('session:one');
  assert.equal(store.getState().projection, cached);
  assert.equal(store.getState().loading, false);
  assert.equal(readSignal.aborted, true, 'only the previous view read is cancelled');
  await openingOne;
  assert.equal(requests, 2, 'cached idle history is not fetched again when its revision is unchanged');
  await store.getState().refresh();
  assert.equal(requests, 2, 'idle polling reads status, not full history');
  const count = requests;
  await store.getState().activateSession('session:one');
  assert.equal(requests, count, 'selecting the active session does not reopen it');
  releaseSlow();
  await openingTwo;
  assert.equal(store.getState().sessionId, 'session:one');
  assert.equal(store.getState().projection.sessionId, 'session:one');
  const changed = await actors[0].submit({ schemaVersion: 'achbit.command.v3', type: 'session.model-settings.set', commandId: 'command:cache-profile', sessionId: 'session:one', settings: { profileId: 'profile:test', reasoningEffortOverride: 'low' } });
  assert.equal(changed.status, 'accepted');
  projections['session:one'] = await actors[0].snapshot();
  await store.getState().refresh();
  assert.equal(requests, 3, 'a newer server revision invalidates the cached snapshot');
  assert.equal(store.getState().projection.modelSettings.reasoningEffortOverride, 'low');
  await store.getState().activateSession('session:two');
  assert.equal(requests, 4, 'an aborted late response was not installed in the recent-session cache');
});

test('navigation refreshes the catalog for an externally created session and preserves read errors', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:external';
  await createSession(journal, sessionId, [workspaceBinding]);
  const actor = actorWith(journal, sessionId, { async *stream() {} }, emptyKernel(), fakeRunPreparation().port, 'external');
  t.after(() => actor.dispose());
  const projection = await actor.snapshot();
  const store = await loadGuiModelStore(t);
  const paths = [];
  let failCatalog = false;
  installGuiFetch(t, async (url, init) => {
    paths.push(url.pathname);
    if (url.pathname === '/api/conversation/catalog') {
      if (failCatalog) throw new Error('catalog read interrupted');
      return Response.json({ ok: true, data: { projects: [], sessions: [{ id: sessionId, title: 'External conversation',
        workspaceBindings: [workspaceBinding], createdAt: '2026-10-18T00:00:00Z', updatedAt: '2026-10-18T00:00:00Z' }] } });
    }
    if (url.pathname.endsWith('/read')) return journalPageResponse(journal, sessionId, init);
    assert.match(url.pathname, /\/projection$/);
    return Response.json({ ok: true, data: projection });
  });
  await store.getState().activateSession(sessionId);
  assert.equal(store.getState().projection.sessionId, sessionId);
  assert.equal(store.getState().loading, false);
  assert.equal(paths[0],'/api/conversation/catalog');assert.ok(paths.some(p=>p.endsWith('/projection')));assert.ok(!paths.some(p=>p.endsWith('/read')));
  failCatalog = true;
  await store.getState().activateSession('session:unavailable');
  assert.match(store.getState().error, /catalog read interrupted/);
  assert.equal(store.getState().sessionId, sessionId);
  assert.deepEqual(store.getState().projection.messages, projection.messages);
  assert.equal(store.getState().projection.revision, projection.revision);
});
