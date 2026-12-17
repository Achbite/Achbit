import assert from 'node:assert/strict';
import test from 'node:test';
import {
  installPageFixture,
  decodeGuiProjection,
  findReactElement,
  loadGuiModules,
  installGuiFetch,
} from '../gui-projection-contract.mjs';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import { DEFAULT_USER_SETTINGS } from '../../../protocol/dist/index.js';
import {
  actorWith,
  fakeRunPreparation,
  emptyKernel,
  providerEvent,
  createSession,
  waitForProjection,
  waitUntil,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

const subagentFixture = () => ({ enabled: true, profileId: '', reasoningEffort: '', maxConcurrent: 4,
  maxCallsPerRun: 16, maxMembersPerSession: 4, allowMemberAnalysis: true, allowFullConfiguration: false, presets: '[]' });
const userSettingsWithSubagents = settings => ({ ...DEFAULT_USER_SETTINGS, 'workbench.language': 'en-US',
  ...Object.fromEntries(Object.entries(settings).map(([key, value]) => [`agent.subagents.${key}`, value])) });

// TCR: .task-artifacts/T-010-Plugin_Review-20261120/session-settings-gui-TCR.md
test('A/B/C/D keep independent model, effort and subagents; only an explicit edit selects future defaults', async t => {
  const journal = new InMemoryCommandJournal(), actors = new Map(), writes = [];
  const initial = subagentFixture(), a = 'session:settings-a', b = 'session:settings-b', c = 'session:settings-c', d = 'session:settings-d';
  const off = { ...initial, enabled: false }, on = { ...initial, enabled: true, maxConcurrent: 7 };
  const savedA = { ...off, profileId: 'profile:chosen', reasoningEffort: 'low', allowFullConfiguration: true };
  let saved = initial, failure = '', lastModel = 'profile:gpt';
  let profiles = [{ id: 'profile:gpt', name: 'GPT', enabled: true, thinking: 'enabled' },
    { id: 'profile:deepseek', name: 'DeepSeek', enabled: true, thinking: 'enabled' }];
  const catalog = () => ({ projects: [], sessions: [...actors.keys()].map(id => ({ id, title: id, workspaceBindings: [], createdAt: 'now', updatedAt: 'now' })) });
  const create = async (sessionId, settings, model = {}) => {
    await journal.createSession({ sessionId, displayTitle: sessionId, workspaceBindings: [], subagentSettings: settings, ...model });
    actors.set(sessionId, actorWith(journal, sessionId, { async *stream(request) {
      assert.ok([a, c, d].includes(sessionId), 'no edit or navigation may start B');
      yield providerEvent(request.requestId, 'text.delta', { text: 'Done.' });
      yield providerEvent(request.requestId, 'completed', {});
    } }, emptyKernel(), fakeRunPreparation({ contextWindowTokens: 65536, subagentSettings: settings }).port, sessionId));
  };
  await create(a, initial); await create(b, off);
  t.after(() => Promise.all([...actors.values()].map(actor => actor.dispose())));
  const ok = data => Response.json({ ok: true, data });
  installPageFixture(t,async id=>actors.get(id).snapshot(), async (url, init) => {
    const path = decodeURIComponent(url.pathname);
    if (init.method === 'POST' || init.method === 'PATCH') writes.push([path, JSON.parse(init.body)]);
    if (path === '/api/user-settings') {
      assert.equal(init.method ?? 'GET', 'GET', 'Host remembers an existing Session edit; GUI must not issue a second PATCH');
      if (failure === 'read') return Response.json({ ok: false, message: 'fixture_readback_failed' });
      return ok({ settings: userSettingsWithSubagents(saved), runtimeSettings: userSettingsWithSubagents(initial), storePath: 'fixture' });
    }
    if (path === '/api/llm/profiles') {
      assert.equal(init.method ?? 'GET', 'GET', 'settings commands own the complete new-chat default; no duplicate model PATCH');
      return ok({ profiles, defaultProfileId: lastModel, connections: [] });
    }
    if (path === '/api/conversation/catalog') return ok(catalog());
    if (path === '/api/conversation/statuses') return ok(await Promise.all([...actors].map(async ([sessionId, actor]) => {
      const p = await actor.snapshot(); return { sessionId, revision: p.revision, run: p.run && { runId: p.run.runId, status: p.run.status } };
    })));
    if (path === '/api/conversation/plugins') return ok({ revision: 'catalog:empty', plugins: [] });
    if (path === '/api/conversation/sessions') {
      const input = JSON.parse(init.body);
      const nextId = actors.has(c) ? d : c;
      assert.deepEqual(input.subagentSettings, on, 'each new conversation takes one copy of the last edited B, not a live link');
      assert.deepEqual([input.profileId, input.recipe], ['profile:deepseek', { reasoningEffort: 'medium' }]);
      await create(nextId, input.subagentSettings, { profileId: input.profileId, recipe: input.recipe });
      const first = await actors.get(nextId).snapshot();
      assert.deepEqual(first.modelSettings, { profileId: 'profile:deepseek', reasoningEffortOverride: 'medium' }, 'creation owns the tuple before a message is sent');
      return ok(first);
    }
    const [, id, route] = path.match(/^\/api\/conversation\/sessions\/(session:[^/]+)\/(commands|projection)$/u) ?? [];
    const actor = actors.get(id); assert.ok(actor, `unhandled transport: ${path}`);
    if (route === 'projection') return ok(await actor.snapshot());
    const command = JSON.parse(init.body);
    if (command.type === 'session.subagent-settings.set' && failure === 'before') return Response.json({ ok: false, message: 'fixture_session_write_failed' });
    const reply = await actor.submit(command);
    if (command.rememberAsDefault === false) {
      assert.equal(command.type, 'session.model-settings.set');
      return ok(reply);
    }
    if (reply.status === 'accepted' && ['session.model-settings.set', 'session.subagent-settings.set'].includes(command.type)) {
      const projection = await actor.snapshot();
      if (failure === 'afterCommit') return Response.json({ ok: false, error: 'conversation_defaults_save_failed',
        message: 'Session saved; fixture defaults storage failed', data: { sessionCommitted: true, defaultsSaved: false, commandReply: reply } });
      saved = { ...projection.subagentSettings };
      if (projection.modelSettings) {
        lastModel = projection.modelSettings.profileId;
        profiles = profiles.map(item => item.id === lastModel ? { ...item, reasoningEffort: projection.modelSettings.reasoningEffortOverride ?? item.reasoningEffort } : item);
      }
    }
    return ok(reply);
  });
  const [{ useLocalAgentStore: store, createLocalAgentStore }, { useSettingsStore }, { default: Subagents }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/state/settingsStore.ts', '/src/components/settings-center/model-services/SubagentSettings.tsx',
  ]);
  const prime = async target => {
    await target.getState().refreshProfiles();
    target.setState({ catalog: catalog(), sessionStatuses: Object.fromEntries([...actors.keys()].map(key => [key, { sessionId: key, revision: 1, run: null }])) });
  };
  await useSettingsStore.getState().loadUserSettings(); await prime(store);
  const React = await import('react'), { renderToStaticMarkup } = await import('react-dom/server');
  const render = () => {
    Object.assign(store.getInitialState(), store.getState()); Object.assign(useSettingsStore.getInitialState(), useSettingsStore.getState());
    let tree; function Probe() { tree = Subagents({ profiles: [], connections: [] }); return tree; }
    renderToStaticMarkup(React.createElement(Probe)); return tree;
  };
  const enabled = () => findReactElement(findReactElement(render(), node => node.type === 'label' && node.props.className === 'model-toggle-row' && node.props.children[0].props.children === 'Enable subagents'), node => typeof node.props.checked === 'boolean');
  await store.getState().activateSession(a);
  assert.equal(await store.getState().selectModel(profiles[0].id, 'max'), true);
  enabled().props.onChange({ target: { checked: false } });
  await waitUntil(() => !store.getState().subagentSettingsBusy && saved.enabled === false);
  findReactElement(render(), node => node.props.profileId !== undefined && node.props.mainProfileId !== undefined)
    .props.onChange({ profileId: savedA.profileId, reasoningEffort: savedA.reasoningEffort });
  await waitUntil(() => !store.getState().subagentSettingsBusy && saved.profileId === savedA.profileId);
  const fullLabel = findReactElement(render(), node => node.type === 'label' && node.props.className === 'model-toggle-row' && Array.isArray(node.props.children[0].props.children) && node.props.children[0].props.children.includes('Allow agents to fully configure subagents'));
  findReactElement(fullLabel, node => node.props.checked === false).props.onChange({ target: { checked: true } });
  await waitUntil(() => !store.getState().subagentSettingsBusy && saved.allowFullConfiguration);
  assert.deepEqual(saved, savedA);
  await store.getState().activateSession(b);
  assert.equal(await store.getState().selectModel(profiles[1].id, 'medium'), true);
  assert.deepEqual(useSettingsStore.getState().effectiveSettings, userSettingsWithSubagents(off), 'model-only edit remembers B’s complete subagent settings, not A’s');
  await store.getState().activateSession(a);
  assert.equal(await store.getState().selectModel('profile:gpt', 'max'), true);
  assert.equal(lastModel, 'profile:gpt');
  await store.getState().activateSession(b);
  await store.getState().setSubagentSettings(on);
  assert.equal(store.getState().defaultProfileId, 'profile:deepseek', 'subagent-only edit restores B’s model and effort as the new default');
  assert.equal(store.getState().profiles.find(item => item.id === 'profile:deepseek').reasoningEffort, 'medium');
  assert.equal(enabled().props.checked, true);
  assert.deepEqual(useSettingsStore.getState().effectiveSettings, userSettingsWithSubagents(on));
  const assertView = (target, id, model, effort, settings) => {
    const state = target.getState();
    assert.equal(state.sessionId, id); assert.equal(state.selectedProfileId, model); assert.equal(state.reasoningEffortOverride, effort);
    assert.deepEqual((state.projection ?? state.currentRun).subagentSettings, settings);
  };
  const n = writes.length;
  await store.getState().activateSession(a); await store.getState().refresh();
  assertView(store, a, 'profile:gpt', 'max', savedA); assert.equal(enabled().props.checked, false);
  assert.equal(writes.length, n, 'reading A does not make A the new default');
  store.getState().startNewSession();
  assert.equal(store.getState().selectedProfileId, 'profile:deepseek'); assert.equal(store.getState().reasoningEffortOverride, 'medium');
  assert.deepEqual(store.getState().draftSubagentSettings, on);
  await store.getState().sendMessage('Materialize C.');
  await waitForProjection(actors.get(c), state => state.run?.status === 'completed');
  await store.getState().refresh(); assertView(store, c, 'profile:deepseek', 'medium', on);
  await store.getState().activateSession(a);
  const beforeSend = writes.length;
  await store.getState().sendMessage('Ordinary message from A, not a settings edit.');
  await waitForProjection(actors.get(a), state => state.run?.status === 'completed');
  assert.deepEqual(writes.slice(beforeSend).filter(([path]) => !path.endsWith('/read')).map(([, body]) => body.type), ['message.submit']);
  store.getState().startNewSession();
  assert.deepEqual([store.getState().selectedProfileId, store.getState().reasoningEffortOverride, store.getState().draftSubagentSettings], ['profile:deepseek', 'medium', on]);
  await store.getState().sendMessage('Materialize D.'); await waitForProjection(actors.get(d), state => state.run?.status === 'completed');
  await store.getState().refresh(); assertView(store, d, 'profile:deepseek', 'medium', on);
  await store.getState().activateSession(b);
  assert.equal(await store.getState().selectModel('profile:deepseek', 'high'), true);
  const changed = { ...on, enabled: false, profileId: 'profile:chosen', reasoningEffort: 'low', allowFullConfiguration: true };
  failure = 'before'; await assert.rejects(store.getState().setSubagentSettings(changed), /fixture_session_write_failed/);
  assert.deepEqual((store.getState().projection ?? store.getState().currentRun).subagentSettings, on); assert.deepEqual(saved, on);
  failure = 'afterCommit'; const partial = { ...on, maxConcurrent: 5 };
  await assert.rejects(store.getState().setSubagentSettings(partial), /conversation_defaults_save_failed:Session saved; fixture defaults storage failed/);
  assert.deepEqual((store.getState().projection ?? store.getState().currentRun).subagentSettings, partial, 'a failed default write cannot erase an acknowledged Session edit');
  assert.deepEqual(saved, on, 'the failed new-chat default was neither inferred nor retried');
  assert.match(store.getState().error, /fixture defaults storage failed/);
  assert.equal(await store.getState().selectModel('profile:deepseek', 'max'), false);
  assertView(store, b, 'profile:deepseek', 'max', partial);
  assert.equal(profiles.find(item => item.id === 'profile:deepseek').reasoningEffort, 'high', 'failed defaults leave previous model preference intact');
  failure = 'read'; await assert.rejects(store.getState().setSubagentSettings(changed), /fixture_readback_failed/);
  assert.deepEqual((store.getState().projection ?? store.getState().currentRun).subagentSettings, changed, 'an acknowledged Session edit survives a readback failure');
  assert.deepEqual(saved, changed); assert.match(useSettingsStore.getState().errorMessage, /fixture_readback_failed/);
  failure = ''; await useSettingsStore.getState().loadUserSettings();
  const reopened = createLocalAgentStore(); await prime(reopened); const afterEdits = writes.length;
  for (const [id, model, effort, settings] of [[a, 'profile:gpt', 'max', savedA], [b, 'profile:deepseek', 'max', changed], [c, 'profile:deepseek', 'medium', on], [d, 'profile:deepseek', 'medium', on]]) {
    await reopened.getState().activateSession(id); await reopened.getState().refresh(); assertView(reopened, id, model, effort, settings);
  }
  assert.equal(writes.length, afterEdits, 'refreshing and opening saved Sessions do not write their settings back');
  const projection = await actors.get(b).snapshot(); assert.deepEqual((await decodeGuiProjection(projection)).subagentSettings, changed);
  await assert.rejects(decodeGuiProjection({ ...projection, subagentSettings: { ...changed, maxConcurrent: 0 } }), /conversation_projection_invalid/);

  // A classic team binds the center model to its open conversation only.
  const defaults = structuredClone({ lastModel, profiles, saved });
  const previousWrites = writes.length;
  assert.equal(await reopened.getState().selectModel('profile:gpt', 'low', { sessionId: a }), false);
  assert.equal(writes.length, previousWrites, 'stale dialog cannot edit another conversation');
  assert.equal(await reopened.getState().selectModel('profile:gpt', 'low', { sessionId: d }), true);
  assert.equal(writes.length, previousWrites + 1);
  assert.equal(writes.at(-1)[1].rememberAsDefault, false);
  assertView(reopened, d, 'profile:gpt', 'low', on);
  const fresh = createLocalAgentStore();
  await prime(fresh);
  assert.deepEqual({ lastModel, profiles, saved }, defaults);
  assert.equal(fresh.getState().defaultProfileId, defaults.lastModel);
  await fresh.getState().activateSession(d);
  assertView(fresh, d, 'profile:gpt', 'low', on);
});

test('draft subagent edits save future defaults without starting a Session; creation carries one private copy', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:subagent-draft';
  const actor = actorWith(journal, sessionId, { async *stream() { throw new Error('fixture stops before Provider'); } }, emptyKernel(), fakeRunPreparation().port, 'draft');
  t.after(() => actor.dispose());
  const draft = { ...subagentFixture(), profileId: 'profile:draft', reasoningEffort: 'high' };
  let creation, defaults = subagentFixture(), failure = 'before';
  const profile = { id: 'profile:main', name: 'Main', enabled: true, thinking: 'enabled', reasoningEffort: 'high' };
  const external = { id: 'profile:other', name: 'Other', enabled: true, thinking: 'enabled', reasoningEffort: 'low' };
  const calls = [];
  installGuiFetch(t, async (url, init) => {
    calls.push(url.pathname);
    if (url.pathname === '/api/conversation/sessions') {
      creation = JSON.parse(init.body);
      await journal.createSession({ sessionId, displayTitle: 'Draft', workspaceBindings: [], subagentSettings: creation.subagentSettings,
        profileId: creation.profileId ?? external.id, recipe: creation.recipe ?? { reasoningEffort: 'medium' } });
      return Response.json({ ok: true, data: await actor.snapshot() });
    }
    if (url.pathname === '/api/llm/profiles') {
      assert.equal(init.method ?? 'GET', 'GET');
      return Response.json({ ok: true, data: { profiles: [{ ...profile, reasoningEffort: 'medium' }, external], connections: [], defaultProfileId: external.id } });
    }
    if (url.pathname === '/api/user-settings') {
      if (init.method === 'PATCH') {
        const { patches } = JSON.parse(init.body);
        assert.deepEqual(patches, Object.fromEntries(Object.entries(draft).map(([key, value]) => [`agent.subagents.${key}`, value])));
        if (failure === 'before') return Response.json({ ok: false, message: 'fixture_global_write_failed' });
        defaults = { ...draft };
        return Response.json({ ok: true, data: { settings: userSettingsWithSubagents(defaults), changedKeys: Object.keys(patches), activation: 'nextRun' } });
      }
      if (failure === 'read') return Response.json({ ok: false, message: 'fixture_readback_failed' });
      assert.equal(init.method ?? 'GET', 'GET');
      const settings = userSettingsWithSubagents(defaults);
      return Response.json({ ok: true, data: { settings, runtimeSettings: settings, storePath: 'fixture' } });
    }
    if (url.pathname === '/api/conversation/catalog') return Response.json({ ok: true, data: { projects: [], sessions: [] } });
    if (url.pathname.endsWith('/commands')) return Response.json({ ok: false, error: 'fixture_message_not_submitted' }, { status: 500 });
    throw new Error(`unexpected request ${url.pathname}`);
  });
  const [{ useLocalAgentStore: store }, { useSettingsStore }] = await loadGuiModules(t, ['/src/state/localAgentStore.ts', '/src/state/settingsStore.ts']);
  store.setState({ profiles: [profile], selectedProfileId: profile.id, reasoningEffortOverride: 'high', draftProjectId: 'project:chosen' });
  await assert.rejects(store.getState().setSubagentSettings(draft), /fixture_global_write_failed/);
  assert.equal(store.getState().draftSubagentSettings, null); assert.deepEqual(defaults, subagentFixture());
  failure = 'read'; await assert.rejects(store.getState().setSubagentSettings(draft), /fixture_readback_failed/);
  assert.deepEqual(store.getState().draftSubagentSettings, draft, 'a successful defaults write is not undone by a failed readback');
  assert.match(useSettingsStore.getState().errorMessage, /fixture_readback_failed/);
  failure = ''; await useSettingsStore.getState().loadUserSettings();
  assert.equal(store.getState().sessionId, null);
  assert.deepEqual(calls, Array(4).fill('/api/user-settings'), 'editing only contacts user defaults and never creates a Session or Loop');
  assert.deepEqual(defaults, draft);
  defaults = { ...draft, enabled: !draft.enabled }; // Another window edited the complete default after this draft opened.
  await useSettingsStore.getState().loadUserSettings(); await store.getState().refreshProfiles();
  assert.equal(store.getState().defaultProfileId, external.id);
  assert.deepEqual([store.getState().selectedProfileId, store.getState().reasoningEffortOverride], [profile.id, 'high']);
  await assert.rejects(store.getState().sendMessage('Start after configuring.'), /fixture_message_not_submitted/);
  assert.deepEqual(creation, { profileId: profile.id, recipe: { reasoningEffort: 'high' }, projectId: 'project:chosen', subagentSettings: draft });
  assert.deepEqual((await actor.snapshot()).modelSettings, { profileId: profile.id, reasoningEffortOverride: 'high' }, 'the failed first message did not hide a mismatched creation tuple');
  assert.deepEqual(store.getState().projection.subagentSettings, draft, 'a later global preference cannot change this draft on submit');
  store.getState().startNewSession();
  assert.deepEqual(store.getState().draftSubagentSettings, defaults, 'the next new conversation uses the newer saved preference');
  assert.deepEqual(useSettingsStore.getState().effectiveSettings, userSettingsWithSubagents(defaults));
});
