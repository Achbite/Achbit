import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { installGuiFetch, loadGuiModule, loadGuiModules } from './gui-projection-contract.mjs';

const nativeService = '/src/services/managedNative.ts';
const signal = new AbortController().signal;
const target = 'workstation-daf0';
const host = {
  target, platform: 'linux-arm64', marketConfigured: true, schemaVersion: 2, operation: null,
  pdf: { registrationId: 'native:achbit-pdf', state: 'bundled', version: null,
    previousVersion: null, enabled: false, revision: 8, error: null },
};
const release = { version: '1.1.0', sha256: 'a'.repeat(64), bytes: 567 };
const plan = { planId: 'plan:1', target, revision: 8, action: 'install', ...release };
const receipt = { operationId: 'op:1', action: 'install', status: 'pending', stage: 'queued', error: null };
const ok = data => Response.json({ ok: true, data });

test('only a missing v2 route permits legacy management, not an unavailable or malformed Host', async t => {
  const { readNativeStatus } = await loadGuiModule(t, nativeService);
  let reply;
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/host/plugins/v2/status');
    assert.equal(init.method, 'GET');
    assert.equal(init.signal, signal);
    return reply;
  });
  reply = new Response(null, { status: 404 });
  assert.equal(await readNativeStatus(signal), null);
  reply = Response.json({ ok: false, error: 'host_proxy_route_forbidden' }, { status: 404 });
  assert.equal(await readNativeStatus(signal), null);
  reply = Response.json({ ok: false, message: 'Access denied' }, { status: 401 });
  await assert.rejects(readNativeStatus(signal), /Access denied/);
  for (const data of [null, { ...host, schemaVersion: 1 }, { ...host, operation: { ...receipt, stage: 'completed' } },
    ...[{ registrationId: 'other' }, { enabled: 1 }, { bundledAvailable: 'false' }, { bundledAvailable: null },
      { bundledAvailable: false }, { revision: -1 }, { state: 'installed' }].map(changes =>
      ({ ...host, pdf: { ...host.pdf, ...changes } }))]) {
    reply = ok(data);
    await assert.rejects(readNativeStatus(signal), /Invalid native plugin/);
  }
  reply = ok(host);
  assert.deepEqual(await readNativeStatus(signal), host);
  const leanHost = { ...host, pdf: { ...host.pdf, state: 'removed', bundledAvailable: false } };
  reply = ok(leanHost);
  assert.deepEqual(await readNativeStatus(signal), leanHost);
});

test('reader management offers only actions supported by the executing Host', async t => {
  const { NativeManagement } = await loadGuiModule(t, '/src/components/settings-center/sections/ManagedNative.tsx');
  const render = (changes, marketConfigured = true, language = 'en-US') => renderToStaticMarkup(createElement(NativeManagement, {
    language, manager: { host: { ...host, marketConfigured } }, entry: { ...host.pdf, state: 'removed', ...changes },
  }));
  const missing = render({ bundledAvailable: false });
  assert.match(missing, /Not installed/);
  assert.match(missing, /View versions in marketplace/);
  assert.match(missing, /workstation-daf0/);
  assert.doesNotMatch(missing, /Restore|Removed/);
  const noMarket = render({ bundledAvailable: false }, false, 'zh-CN');
  assert.match(noMarket, /未配置.*可信来源/);
  assert.doesNotMatch(noMarket, /<button/);
  for (const prior of [{}, { bundledAvailable: true }]) {
    const removed = render(prior, false, 'zh-CN');
    assert.match(removed, /已移除/);
    assert.match(removed, /恢复内置版/);
  }
  const installed = { state: 'installed', bundledAvailable: false, version: '1.1.0', previousVersion: '1.0.0' };
  const separate = render(installed, false);
  assert.match(separate, /Roll back/);
  assert.match(separate, /Remove/);
  assert.doesNotMatch(separate, /Restore/);
  const damaged = { ...installed, state: 'damaged' };
  assert.doesNotMatch(render(damaged, false), /Repair/);
  assert.match(render(damaged, true), /Repair/);
});

test('planning never applies a change and pins the displayed version, target, registration and digest', async t => {
  const { readNativeReleases, planNativeAction } = await loadGuiModule(t, nativeService);
  let result = { target, versions: [release] };
  installGuiFetch(t, (url, init) => {
    assert.ok(['/api/host/plugins/v2/market', '/api/host/plugins/v2/plan'].includes(url.pathname));
    if (init.body) assert.deepEqual(JSON.parse(init.body), { action: 'install', revision: 8, target, version: release.version });
    return ok(result);
  });
  assert.deepEqual(await readNativeReleases(target, signal), { [host.pdf.registrationId]: [release] });
  await assert.rejects(readNativeReleases('other', signal), /unexpected Host/);
  result = { target, versions: [release, release] };
  await assert.rejects(readNativeReleases(target, signal), /release list/);
  await assert.rejects(planNativeAction(host, host.pdf.registrationId, 'update', signal), /version selection/);
  for (const change of [{ action: 'remove' }, { target: 'other' }, { revision: 9 }, { version: '1.2.0' },
    { sha256: 'b'.repeat(64) }, { bytes: release.bytes + 1 }]) {
    result = { ...plan, ...change };
    await assert.rejects(planNativeAction(host, host.pdf.registrationId, 'install', signal, release), /plan changed/);
  }
  result = plan;
  assert.deepEqual(await planNativeAction(host, host.pdf.registrationId, 'install', signal, release), plan);
});

test('apply, progress and cancellation use only the confirmed plan and specified operation', async t => {
  const { applyNativePlan, readNativeOperation } = await loadGuiModule(t, nativeService);
  let result = receipt;
  const paths = [];
  installGuiFetch(t, (url, init) => {
    paths.push(url.pathname.split('/').at(-1));
    assert.equal(init.method, 'POST');
    assert.deepEqual(JSON.parse(init.body), paths.at(-1) === 'apply'
      ? { planId: plan.planId, requestId: 'request:1' } : { operationId: receipt.operationId });
    return ok(result);
  });
  assert.deepEqual(await applyNativePlan(plan, 'request:1', signal), receipt);
  result = { ...receipt, status: 'running', stage: 'preparing' };
  assert.deepEqual(await readNativeOperation(receipt.operationId, signal), result);
  result = { ...receipt, operationId: 'op:2' };
  await assert.rejects(readNativeOperation(receipt.operationId, signal), /operation changed/);
  result = { ...receipt, status: 'cancelled', stage: 'cancelled' };
  assert.deepEqual(await readNativeOperation(receipt.operationId, signal, true), result);
  assert.deepEqual(paths, ['apply', 'operation', 'operation', 'cancel']);
});

test('PDF selection honors native input, explicit readers, and current availability without changing the draft', async t => {
  const { requiredFilesystemPluginSelections: select, pdfReaderSelection: preview } =
    await loadGuiModule(t, '/src/state/local-agent/draftSession.ts');
  const pdf = [{ kind: 'file', path: '/report.PDF' }];
  const first = { uri: 'plugin://pdf@first-party', displayName: 'PDF Reader', activationMediaTypes: ['application/pdf'],
    enabled: true, available: true };
  const second = { ...first, uri: 'plugin://other@mounted' };
  const both = { plugins: [first, second] };
  const explicit = [{ uri: second.uri, label: 'Other', selectionId: 'manual' }];
  assert.deepEqual(select(both, pdf, [], true), []);
  assert.equal(preview(both, pdf, [], false).issue, 'choose');
  assert.throws(() => select(both, pdf, [], false), /plugin_selection_unavailable/);
  assert.deepEqual(select(both, pdf, explicit, false), explicit);
  for (const disabled of [{ enabled: false }, { available: false }]) {
    const catalog = { plugins: [first, { ...second, ...disabled }] };
    assert.equal(preview(catalog, pdf, [], false).reader.uri, first.uri);
    assert.equal(select(catalog, pdf, [], false)[0].uri, first.uri);
    assert.equal(preview(catalog, pdf, explicit, false).issue, 'missing');
    assert.equal(preview(catalog, pdf, explicit, false).guidance, 'selectedUnavailable');
    assert.throws(() => select(catalog, pdf, explicit, false), /plugin_selection_unavailable/);
  }
  assert.equal(preview({ plugins: [] }, pdf, [], false).issue, 'missing');
  assert.equal(preview({ plugins: [] }, pdf, [], false).guidance, 'missing');
  assert.equal(preview({ plugins: [] }, pdf, [], true), null);
  assert.equal(preview({ plugins: [] }, [{ kind: 'file', path: '/report.txt' }], [], false), null);
  const preferred = [{ ...explicit[0], uri: first.uri }];
  const replaced = { plugins: [second] };
  assert.equal(preview(replaced, pdf, preferred, false).guidance, 'selectedUnavailable');
  assert.throws(() => select(replaced, pdf, preferred, false), /plugin_selection_unavailable/);
  assert.equal(preview(replaced, pdf, [], false).reader.uri, second.uri);
  const disabled = { ...first, enabled: false, available: false };
  const unavailable = { ...disabled, error: { code: 'pdf_reader_unavailable', message: 'Withdrawn' } };
  assert.equal(preview({ plugins: [disabled] }, pdf, [], false).guidance, 'readerDisabled');
  for (const blocked of [unavailable, { ...unavailable, enabled: true }, { ...first, available: false }]) {
    assert.equal(preview({ plugins: [blocked] }, pdf, [], false).guidance, 'readerUnavailable');
    assert.throws(() => select({ plugins: [blocked] }, pdf, [], false), /plugin_selection_unavailable/);
  }
  assert.deepEqual(pdf, [{ kind: 'file', path: '/report.PDF' }]);
});

test('a PDF queued beside a decision card uses the active run and never blocks the card answer', async t => {
  const [{ useLocalAgentStore: store }, { useAgentComposer }, { emptyComposerState }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/components/local-agent/useAgentComposer.ts', '/src/components/local-agent/composerSubmission.ts',
  ]);
  const previousStorage = globalThis.sessionStorage, previousDocument = globalThis.document;
  t.after(() => {
    if (previousStorage === undefined) delete globalThis.sessionStorage; else globalThis.sessionStorage = previousStorage;
    if (previousDocument === undefined) delete globalThis.document; else globalThis.document = previousDocument;
  });
  const saved = { ...emptyComposerState(), draft: '/focus queued text', filesystemPaths: [{ kind: 'file', path: '/report.pdf' }] };
  globalThis.sessionStorage = { getItem: key => key.startsWith('achbit:composer:') ? JSON.stringify(saved) : null,
    setItem() {}, removeItem() {} };
  globalThis.document = { activeElement: null };
  const sessionId = 'session:reader', runId = 'run:waiting', media = ['application/pdf'];
  const approval = { runId, approvalId: 'approve', callId: 'call', preview: {} };
  const question = { runId, interactionId: 'question', kind: 'question', mode: 'wait', status: 'pending', allowFreeform: true };
  const plan = { runId, planId: 'review', revision: 1 };
  const answers = [];
  const reader = { uri: 'plugin://pdf@first-party', displayName: 'PDF Reader', enabled: true, available: true, activationMediaTypes: media };
  let composer;
  function Probe() { composer = useAgentComposer('en-US', () => {}); return null; }
  const render = (decision, plugins = [], native = false) => {
    const profile = { id: 'current', kind: 'openaiCompatible', thinking: 'disabled', enabled: true, fileInputMediaTypes: native ? [] : media };
    const run = { runId, status: 'waiting', fileInputMediaTypes: native ? media : [],
      waitingReason: decision.pendingApproval ? 'approval' : decision.pendingPlan ? 'plan' : 'userInput' };
    const projection = { sessionId, run, ...decision, interactions: decision.pendingInteraction ? [question] : [],
      plans: decision.pendingPlan ? [plan] : [], contextCompositions: [], queuedInputs: [] };
    store.setState({ sessionId, projection, profiles: [profile], selectedProfileId: profile.id,
      pluginCatalog: { revision: 'fixture', plugins }, runtimeReady: true, loading: false, submitting: false,
      sendMessage: () => assert.fail('blocked attachments must not reach message submission'),
      focusContext: () => assert.fail('a queued /focus is literal text'),
      respondApproval: async choice => answers.push(choice), respondInteraction: async answer => answers.push(answer),
      respondPlan: async answer => answers.push(answer) });
    Object.assign(store.getInitialState(), store.getState());
    renderToStaticMarkup(createElement(Probe));
  };
  for (const decision of [{ pendingApproval: approval }, { pendingInteraction: question }]) {
    render(decision);
    assert.equal(composer.pdfIssue, 'missing');
    assert.equal(composer.canSend, false);
    await composer.submitDraft();
    if (decision.pendingApproval) await composer.respondApproval('deny');
    else await composer.respondInteraction('Keep the report', question.interactionId);
    render(decision, [reader, { ...reader, uri: 'plugin://second@mounted' }]);
    assert.equal(composer.pdfIssue, 'choose');
    assert.equal(composer.canSend, false);
    render(decision, [], true);
    assert.equal(composer.pdfIssue, undefined);
    assert.equal(composer.canSend, true, 'the active run accepts PDFs even after a profile change');
  }
  render({ pendingPlan: plan });
  assert.equal(composer.pdfIssue, undefined);
  assert.equal(composer.canSend, true);
  await composer.submitDraft();
  assert.deepEqual(answers, ['deny', 'Keep the report', { kind: 'requestRevision', text: saved.draft }]);
});

test('a local registration needs an exact Host receipt to claim the marketplace release', async t => {
  const { fetchInstalledMarketplacePlugins, matchesMarketplaceReceipt } =
    await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  const market = { id: 'echo', version: '1.0.0', sha256: 'a'.repeat(64) };
  const entry = { id: market.id, version: market.version, kind: 'guidance', install: { manifestId: 'Echo', sha256: market.sha256 } };
  const item = { id: 'Echo', kind: entry.kind, path: '/sample/SKILL.md', registrationId: 'guidance:mounted', name: 'Echo' };
  const rows = [item, ...[market, { ...market, id: 'copy' }, { ...market, version: '2.0.0' },
    { ...market, sha256: 'b'.repeat(64) }].map(marketplace => ({ ...item, marketplace }))];
  installGuiFetch(t, () => ok({ plugins: rows }));
  const inventory = await fetchInstalledMarketplacePlugins();
  assert.deepEqual(inventory, rows);
  assert.deepEqual(inventory.map(plugin => matchesMarketplaceReceipt(plugin, entry)), [false, true, false, false, false]);
});

test('queued disabled-list writes compare the original list and preserve unrelated disabled tools', async t => {
  const { useSettingsStore } = await loadGuiModule(t, '/src/state/settingsStore.ts');
  const old = JSON.stringify(['plugin://pdf@first-party', 'plugin://unknown@custom']);
  const changed = JSON.stringify([...JSON.parse(old), 'plugin://github@first-party']);
  const settings = { ...useSettingsStore.getState().userSettings, 'plugins.disabled': old };
  useSettingsStore.setState({ userSettings: settings, effectiveSettings: settings });
  let payload;
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    payload = JSON.parse(init.body);
    return Response.json({ ok: false, message: 'Plugin preferences changed' });
  });
  const writing = useSettingsStore.getState().patchUserSetting('plugins.disabled', changed);
  useSettingsStore.setState({ userSettings: { ...settings, 'plugins.disabled': '[]' } });
  assert.equal(await writing, null);
  assert.deepEqual(payload, { expectedDisabledPlugins: old, patches: { 'plugins.disabled': changed } });
  assert.match(useSettingsStore.getState().errorMessage, /preferences changed/);
});

test('a recovered native PDF is gated again after a model change without resolving its handle as a new path', async t => {
  const [{ useLocalAgentStore: store }, { pdfReaderSelection: preview, requiredFilesystemPluginSelections: select },
    { restoreUnappliedInputs }, { emptyComposerState }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/state/local-agent/draftSession.ts',
    '/src/components/local-agent/composerRecovery.ts', '/src/components/local-agent/composerSubmission.ts',
  ]);
  const file = { kind: 'file', referenceId: 'ref:report', workspaceId: 'input:archive', mediaType: 'application/pdf',
    displayName: 'Annual report', logicalPath: 'resources/report', byteLength: 88 };
  const input = { commandId: 'old', messageId: 'message:old', runId: 'run:old', status: 'notApplied', sequence: 1,
    text: 'Read this', filesystemReferences: [file], pluginSelections: [], createdAt: '2026-11-07T00:00:00Z' };
  const recovered = restoreUnappliedInputs(emptyComposerState(), [input]);
  const before = structuredClone(recovered);
  const empty = { revision: 'empty', plugins: [] };
  const reader = { uri: 'plugin://pdf@first-party', displayName: 'PDF Reader', enabled: true, available: true,
    activationMediaTypes: ['application/pdf'] };
  const available = { revision: 'ready', plugins: [reader] };
  assert.equal(preview(empty, [], [], true, recovered.filesystemReferences), null);
  assert.deepEqual(select(available, [], [], true, recovered.filesystemReferences), []);
  assert.equal(preview(empty, [], [], false, recovered.filesystemReferences).issue, 'missing');
  for (const name of [{ displayName: 'history.PDF' }, { logicalPath: 'documents/report.pdf' }]) {
    assert.equal(preview(empty, [], [], false, [{ ...file, mediaType: 'application/octet-stream', ...name }]).issue, 'missing');
  }
  assert.equal(preview(empty, [], [], false, [{ kind: 'directory', displayName: 'archive.pdf', logicalPath: 'archive.pdf' }]), null);
  const another = [{ kind: 'file', path: '/another.pdf' }];
  assert.deepEqual(select(available, another, [], false, recovered.filesystemReferences).map(item => item.uri), [reader.uri]);
  const explicit = [{ selectionId: 'chosen', label: 'Reader', uri: reader.uri }];
  assert.deepEqual(select(available, another, explicit, false, recovered.filesystemReferences), explicit);
  const requests = [];
  installGuiFetch(t, url => { requests.push(url.pathname); throw new Error('unexpected_host_call'); });
  store.setState({ pluginCatalog: empty, profiles: [{ id: 'non-native', enabled: true }], selectedProfileId: 'non-native' });
  await assert.rejects(store.getState().sendMessage(recovered.draft, recovered.filesystemPaths, recovered.pluginSelections,
    [], undefined, [], undefined, recovered), /plugin_selection_unavailable:application\/pdf/);
  assert.deepEqual(requests, [], 'no new session, upload, path resolution or send');
  assert.deepEqual(recovered, before);
  assert.deepEqual(recovered.filesystemPaths, []);
});

test('same-Host release refresh keeps the displayed package and requires reselection after withdrawal', async t => {
  const { releaseChoices } = await loadGuiModule(t, '/src/components/settings-center/sections/ManagedNative.tsx');
  const earlier = { ...release, version: '1.0.0', sha256: 'b'.repeat(64) };
  const newer = { ...release, version: '1.2.0', sha256: 'c'.repeat(64) };
  const initial = releaseChoices([release, earlier], null);
  assert.deepEqual(initial.selected, release);
  const refreshed = releaseChoices([newer, release, earlier], null, earlier);
  assert.deepEqual(refreshed.selected, earlier, 'an explicit older choice survives reordering');
  assert.deepEqual(releaseChoices([newer, release], null, initial.selected).selected, release,
    'a displayed default cannot silently move to a newer release');
  for (const changed of [[], [newer], [newer, { ...earlier, sha256: release.sha256 }],
    [{ ...earlier, bytes: earlier.bytes + 1 }]]) {
    const withdrawn = releaseChoices(changed, null, refreshed.selected);
    assert.equal(withdrawn.selected, null);
    assert.equal(releaseChoices([newer, release], null, withdrawn.selected).selected, null);
    assert.deepEqual(releaseChoices([newer, release], null, newer).selected, newer);
  }
  const installed = releaseChoices([newer, release, earlier], release.version);
  assert.deepEqual(installed.choices, [newer]);
  assert.deepEqual(installed.selected, newer, 'a new installed version starts a fresh choice');
  assert.equal(releaseChoices([], release.version).latest, false);
});

test('a queued plugin source edit cannot restore a mount deleted in another window', async t => {
  const { useSettingsStore: store } = await loadGuiModule(t, '/src/state/settingsStore.ts');
  const key = 'skills.mounts';
  const old = JSON.stringify([{ id: 'first' }, { id: 'second' }]);
  const settings = { ...store.getState().userSettings, [key]: old };
  store.setState({ userSettings: settings, effectiveSettings: settings });
  let body;
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    body = JSON.parse(init.body);
    return Response.json({ ok: false, error: 'plugin_sources_changed', message: 'Refresh before saving.' });
  });
  const patch = JSON.stringify([{ id: 'first' }, { id: 'second', enabled: false }]);
  const saving = store.getState().patchUserSetting(key, patch);
  const newer = JSON.stringify([{ id: 'second' }]);
  store.setState({ userSettings: { ...settings, [key]: newer } });
  assert.equal(await saving, null);
  assert.deepEqual(body, { patches: { [key]: patch }, expectedPluginSources: { [key]: old } });
  assert.equal(store.getState().userSettings[key], newer);
  assert.match(store.getState().errorMessage, /Refresh/);
});

test('signed plugins with identical versions keep distinct registrations, releases, and confirmations', async t => {
  const { readNativeStatus, registrations, readNativeReleases, planNativeAction } = await loadGuiModule(t, nativeService);
  const id = 'native:achbit-arxiv', pdfId = host.pdf.registrationId;
  const arxiv = { ...host.pdf, registrationId: id, bundledAvailable: false, state: 'removed', revision: 27, operation: null };
  const pdf = { ...host.pdf, bundledAvailable: true, operation: receipt };
  const inventory = { ...host, plugins: { [pdfId]: pdf, [id]: arxiv } };
  const paper = { ...release, sha256: 'c'.repeat(64) };
  let result = inventory;
  const requests = [];
  installGuiFetch(t, (url, init) => {
    requests.push(url.pathname.split('/').at(-1));
    if (init.body) assert.deepEqual(JSON.parse(init.body), { registrationId: id, revision: 27,
      target, action: 'install', version: paper.version });
    return ok(result);
  });
  const actual = await readNativeStatus(signal);
  assert.deepEqual(registrations(actual), [pdf, arxiv]);
  assert.deepEqual(registrations(host), [{ ...host.pdf, operation: null }]);
  result = { target, versions: [release], plugins: { [pdfId]: { versions: [release] }, [id]: { versions: [paper] } } };
  assert.deepEqual(await readNativeReleases(target, signal), { [pdfId]: [release], [id]: [paper] });
  assert.deepEqual(requests, ['status', 'market']);
  const preview = { ...plan, ...paper, registrationId: id, revision: 27, effect: 'networkRead',
    enabled: arxiv.enabled, currentVersion: arxiv.version, platform: host.platform };
  for (const change of [{ registrationId: pdfId }, { registrationId: undefined }, { revision: 8 },
    { sha256: release.sha256 }, { effect: 'workspaceRead' }, { platform: 'other' }, { enabled: true },
    { currentVersion: '2.0.0' }]) {
    result = { ...preview, ...change };
    await assert.rejects(planNativeAction(actual, id, 'install', signal, paper), /plan changed/);
  }
  result = preview;
  assert.deepEqual(await planNativeAction(actual, id, 'install', signal, paper), preview);
  await assert.rejects(planNativeAction(host, id, 'install', signal, paper), /Unavailable/);
  assert.equal(requests.filter(route => route === 'plan').length, 9);
  assert.equal(requests.includes('apply'), false);
  for (const change of [{ registrationId: pdfId }, { revision: null }, { operation: { ...receipt, stage: 'committing' } }]) {
    result = { ...inventory, plugins: { ...inventory.plugins, [id]: { ...arxiv, ...change } } };
    await assert.rejects(readNativeStatus(signal), /Invalid native plugin/);
  }
  result = { ...inventory, plugins: { ...inventory.plugins,
    [id]: { ...arxiv, revision: null, state: 'damaged', error: 'Unreadable registration' } } };
  const damaged = await readNativeStatus(signal);
  assert.deepEqual(registrations(damaged)[0], pdf);
  await assert.rejects(planNativeAction(damaged, id, 'repair', signal), /Unavailable/);
  assert.equal(requests.filter(route => route === 'plan').length, 9);
});

test('reader setup requires an opted-in Host and an unbound file with no usable reader', async t => {
  const [{ getPluginCatalog }, { pdfReaderSelection: preview, requiredFilesystemPluginSelections: select }] =
    await loadGuiModules(t, ['/src/services/localAgentApi.ts', '/src/state/local-agent/draftSession.ts']);
  const base = { revision: 'new', plugins: [] };
  let result = base;
  installGuiFetch(t, url => {
    assert.equal(url.pathname + url.search, '/api/conversation/plugins?mediaChoices=1&setupHints=1');
    return ok(result);
  });
  const pdf = [{ kind: 'file', path: '/article.PDF' }];
  const file = [{ kind: 'file', mediaType: 'application/pdf', displayName: 'Article', logicalPath: 'resources/1' }];
  for (const setupMediaTypes of [null, 'application/pdf', ['pdf'], ['application/pdf', 'application/pdf']]) {
    result = { ...base, setupMediaTypes };
    await assert.rejects(getPluginCatalog(), /plugin_catalog_invalid/);
  }
  for (result of [base, { ...base, setupMediaTypes: ['image/png'] }]) {
    assert.equal(preview(await getPluginCatalog(), pdf, [], false).issue, 'missing');
  }
  result = { ...base, setupMediaTypes: ['application/pdf'] };
  const ready = await getPluginCatalog();
  const reader = { uri: 'plugin://pdf@first-party', enabled: true, available: true, activationMediaTypes: ['application/pdf'] };
  const disabled = { ...reader, enabled: false, available: false };
  const other = { ...reader, uri: 'plugin://different@mounted' };
  const explicit = [{ uri: reader.uri, selectionId: 'previous', label: 'PDF' }];
  for (const plugins of [[], [disabled]]) {
    const catalog = { ...ready, plugins };
    assert.equal(preview(catalog, pdf, [], false), null);
    assert.deepEqual(select(catalog, pdf, [], false), []);
    assert.deepEqual(select(catalog, [], [], false, file), []);
    assert.throws(() => select(catalog, pdf, explicit, false), /plugin_selection_unavailable/);
  }
  assert.equal(select({ ...ready, plugins: [disabled, other] }, pdf, [], false)[0].uri, other.uri);
  assert.equal(preview({ ...ready, plugins: [reader, other] }, pdf, [], false).issue, 'choose');
  assert.deepEqual(select({ ...ready, plugins: [reader, other] }, pdf, [], true), []);
});

test('preinstalled releases are versioned independently of user installs and bind plans to that baseline', async t => {
  const { readNativeStatus, registrations, planNativeAction, displayState } = await loadGuiModule(t, nativeService);
  const id = host.pdf.registrationId;
  const entry = { ...host.pdf, bundledAvailable: true, bundledVersion: '1.0.0', effectiveVersion: '1.0.0',
    bundledError: null, removedByUser: false, operation: null };
  const inventory = { ...host, plugins: { [id]: entry } };
  let result = inventory;
  installGuiFetch(t, () => ok(result));
  const status = await readNativeStatus(signal);
  assert.deepEqual(registrations(status), [entry]);
  for (const change of [{ bundledVersion: 'not a version' }, { effectiveVersion: '1.0.1' }, { removedByUser: true },
    { bundledError: false }, { runtimeError: false }, { state: 'removed', removedByUser: true, effectiveVersion: '1.0.0' }]) {
    result = { ...host, plugins: { [id]: { ...entry, ...change } } };
    await assert.rejects(readNativeStatus(signal), /Invalid native plugin/);
  }
  const preview = { ...plan, action: 'update', registrationId: id, effect: 'workspaceRead', platform: host.platform,
    enabled: entry.enabled, currentVersion: null, effectiveVersion: entry.effectiveVersion };
  result = preview;
  assert.deepEqual(await planNativeAction(status, id, 'update', signal, release), preview);
  for (const effectiveVersion of [null, undefined, '0.9.0']) {
    result = { ...preview, effectiveVersion };
    await assert.rejects(planNativeAction(status, id, 'update', signal, release), /plan changed/);
  }
  const damaged = { ...entry, bundledError: 'Program mismatch' };
  assert.equal(displayState(damaged), 'damaged');
  result = { ...preview, action: 'repair', version: damaged.bundledVersion };
  const needsRepair = { ...host, plugins: { [id]: damaged } };
  assert.deepEqual(await planNativeAction(needsRepair, id, 'repair', signal), result);
  result = { ...result, version: '1.0.1' };
  await assert.rejects(planNativeAction(needsRepair, id, 'repair', signal), /plan changed/);
  const absent = { ...entry, state: 'removed', bundledAvailable: false, bundledVersion: null, effectiveVersion: null };
  assert.equal(displayState(absent), 'missing');
  assert.equal(displayState({ ...absent, removedByUser: true }), 'removed');
});
