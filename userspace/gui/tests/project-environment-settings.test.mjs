import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { findReactElement, installGuiFetch, loadGuiModules } from './gui-projection-contract.mjs';

const key = 'agent.projectEnvironments';
async function fixture(t, initialValue) {
  const [{ useSettingsStore: store }, { default: ProjectEnvironmentSettings }] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/components/settings-center/sections/ProjectEnvironmentSettings.tsx',
  ]);
  let settings = { [key]: initialValue }, reject = false;
  const writes = [], requests = [];
  installGuiFetch(t, async (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    if (init.method === 'PATCH') {
      const body = JSON.parse(init.body);
      requests.push(body);
      const { patches } = body;
      writes.push(patches);
      if (reject) return Response.json({ ok: false, message: 'Kernel rejected the map' });
      if ('expectedProjectEnvironments' in body &&
          JSON.stringify(body.expectedProjectEnvironments) !== JSON.stringify(settings[key] ?? null)) {
        return Response.json({ ok: false, error: 'project_environments_changed', message: 'stale snapshot' });
      }
      settings = { ...settings, ...patches };
      return Response.json({ ok: true, data: { settings, activation: 'nextRun', changedKeys: [key] } });
    }
    return Response.json({ ok: true, data: { settings, runtimeSettings: settings, environment: { os: 'windows' } } });
  });
  await store.getState().loadUserSettings();
  const initial = store.getInitialState(), previous = { ...initial };
  t.after(() => Object.assign(initial, previous));
  function render(projectId, chinese = false) {
    Object.assign(initial, store.getState());
    let tree;
    function Probe() { tree = ProjectEnvironmentSettings({ projectId, chinese }); return tree; }
    const html = renderToStaticMarkup(createElement(Probe));
    return { html, click: () => findReactElement(tree, node => !!node.props.onClick).props.onClick() };
  }
  return { writes, requests, render, store, externalSave(value) { settings[key] = value; }, rejectWrites(value) { reject = value; } };
}

test('repair requires an explicit save, keeps all projects, and waits for Kernel acceptance', async t => {
  const map = { a: { kind: 'wsl', distribution: 'Ubuntu', worker: '/opt/achbit/kernel' },
    b: { kind: 'native', shell: 'gitBash', gitBashPath: 'C:/Git/bin/bash.exe' } };
  const { render, writes, store, rejectWrites } = await fixture(t, map);
  assert.match(render('a', true).html, /保存为 JSON 字符串/);
  assert.match(render('b').html, /Save as a JSON string/);
  const missing = render('missing');
  assert.doesNotMatch(missing.html, /<select/);
  assert.deepEqual(writes, []);
  rejectWrites(true);
  await missing.click();
  assert.equal(store.getState().errorMessage, 'Kernel rejected the map');
  assert.deepEqual(store.getState().userSettings[key], map);
  rejectWrites(false);
  await render('missing').click();
  assert.deepEqual(writes, [{ [key]: JSON.stringify(map) }, { [key]: JSON.stringify(map) }]);
  assert.match(render('a').html, /value="Ubuntu"/);
  assert.match(render('b').html, /value="C:\/Git\/bin\/bash.exe"/);
  assert.doesNotMatch(render('missing').html, /Save as a JSON string/);
  await missing.click();
  assert.equal(writes.length, 2, 'a stale repair cannot overwrite newer settings');
});

test('damaged project settings never expose an automatic native replacement', async t => {
  const { render, writes, store } = await fixture(t, undefined);
  assert.match(render('a').html, /<option[^>]*value="native"[^>]*selected/);
  for (const bad of ['{', 'null', '[]', [], false, 42, null, { a: null }, { b: { kind: 'other' } },
    JSON.stringify({ a: { kind: 'wsl', worker: 5 } })]) {
    store.setState({ userSettings: { [key]: bad } });
    const { html } = render('a');
    assert.match(html, /role="alert"/);
    assert.doesNotMatch(html, /<select|<button/);
  }
  assert.deepEqual(writes, []);
});

test('a repair queued after a newer project save cannot replace the newer map', async t => {
  const { render, writes, store } = await fixture(t, { a: { kind: 'native' } });
  const stale = render('a');
  const updated = JSON.stringify({ a: { kind: 'native' }, b: { kind: 'native', shell: 'gitBash' } });
  const first = store.getState().patchUserSetting(key, updated);
  const repair = stale.click();
  await Promise.all([first, repair]);
  assert.deepEqual(writes, [{ [key]: updated }]);
  assert.equal(store.getState().userSettings[key], updated);
  assert.match(store.getState().errorMessage, /Project settings changed/);
});

test('legacy project keys never invoke string coercion during load or repair', async t => {
  const map = { toString: { kind: 'native' } };
  const { render, writes, store } = await fixture(t, map);
  assert.equal(store.getState().errorMessage, null);
  assert.deepEqual(store.getState().userSettings[key], map);
  await render('toString').click();
  assert.deepEqual(writes, [{ [key]: JSON.stringify(map) }]);
  await assert.rejects(store.getState().patchUserSetting(key, []), /agent.projectEnvironments/);
  assert.equal(writes.length, 1);
});

test('a remote save during repair returns the existing conflict without resubmitting', async t => {
  const legacy = { a: { kind: 'native' } };
  const { render, store, requests, externalSave } = await fixture(t, legacy);
  const stale = render('a');
  const winner = JSON.stringify({ ...legacy, b: { kind: 'native' } });
  externalSave(winner);
  await stale.click();
  assert.deepEqual(requests, [{ patches: { [key]: JSON.stringify(legacy) }, expectedProjectEnvironments: legacy }]);
  assert.match(store.getState().errorMessage, /Project settings changed/);
  await store.getState().loadUserSettings();
  assert.equal(store.getState().userSettings[key], winner);
});

test('a missing project key is guarded separately from an unconditional patch', async t => {
  const { store, requests } = await fixture(t, undefined);
  const patch = store.getState().patchUserSetting;
  assert.equal(await patch(key, '{}', { value: undefined, conflictMessage: 'stale' }), 'nextRun');
  assert.equal(await patch(key, '{}', { value: '{}', conflictMessage: 'stale' }), 'nextRun');
  await patch('workbench.language', 'en-US');
  assert.deepEqual(requests, [
    { patches: { [key]: '{}' }, expectedProjectEnvironments: null },
    { patches: { [key]: '{}' }, expectedProjectEnvironments: '{}' },
    { patches: { 'workbench.language': 'en-US' } },
  ]);
});
