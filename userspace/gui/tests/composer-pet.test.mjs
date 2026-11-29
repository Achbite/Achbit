import assert from 'node:assert/strict';
import test from 'node:test';
import { readFile } from 'node:fs/promises';
import { loadGuiModules } from './gui-projection-contract.mjs';

test('several pet skins can be enabled and selected by manifest ID without relaxing unrelated view conflicts', async t => {
  const [{ UiPluginRuntime }, { installedPets }] = await loadGuiModules(t, [
    '/src/ui-plugins/runtime.ts', '/src/ui-plugins/composer-pet/catalog.ts',
  ]);
  const runtime = new UiPluginRuntime(async () => ({
    apply(ctx) { for (const slot of ctx.slots) ctx.register(slot, () => ({ update() {}, dispose() {} })); },
  }), () => () => {});
  t.after(() => runtime.dispose());
  const plugin = (id, slots = ['composer.pet']) => ({
    path: '/installed/' + id, enabled: true, manifest: { id, name: id, entry: 'pet.mjs', slots }, source: id, error: null,
  });
  const a = plugin('a'), b = plugin('b');
  const petIds = () => installedPets(runtime.getSnapshot()).map(p => p.value);
  await runtime.replace([a,b]);
  assert.deepEqual(petIds(), ['plugin:a','plugin:b']);
  const first = runtime.getSnapshot().find(entry => entry.manifest.id === 'a');
  let released = 0;
  runtime.attachView(first, () => { released++; });
  await runtime.replace([{...a, enabled: false},b]);
  assert.equal(released,1);
  assert.deepEqual(petIds(),['plugin:b']);
  await runtime.replace([a,{ ...a, path: '/another/a' }]);
  assert(runtime.getSnapshot().every(entry => entry.status === 'error' && /Duplicate/.test(entry.error)));
  await runtime.replace([plugin('a', ['composer.pet','message.plain']),plugin('b',['composer.pet','message.plain'])]);
  assert(runtime.getSnapshot().every(entry => entry.status === 'error' && /slot already selected/.test(entry.error)));
});

test('all built-in pets use their original eight poses and freeze on expressive frames in reduced motion', async t => {
  const [{ BUILTIN_PETS }, { poseFrame, atlasCell, ballPosition, motions }] = await loadGuiModules(t, [
    '/src/ui-plugins/composer-pet/catalog.ts', '/src/ui-plugins/composer-pet/motion.ts',
  ]);
  for (const id of BUILTIN_PETS) {
    for (const pose of ['rest','alert','happy','sleep','look','scratch','travel','play']) {
      const still = poseFrame(id,pose,0,true);
      assert.equal(poseFrame(id,pose,1260,true), still);
      const cell = atlasCell(id,pose,still);
      assert(cell.col >= 0 && cell.col < cell.cols && cell.row >= 0 && cell.row < cell.rows);
    }
    assert.notEqual(poseFrame(id,'sleep',0,false), poseFrame(id,'sleep',1100,false));
    assert.equal(atlasCell(id,'sleep',0).row,motions[id].octopus ? 3 : 2);
    const left = ballPosition(id,100,true,160,320,-1), right = ballPosition(id,100,true,160,320,1);
    assert.equal(left.x + right.x,320);
    assert.deepEqual(left, ballPosition(id,1600,true,160,320,-1));
    const rimY = motions[id].octopus ? 20 : 16, scale = motions[id].octopus ? 2.5 : 2;
    assert.equal(left.y, (rimY - motions[id].holdAt[1]) * scale);
  }
});

test('the active conversation determines the sustained pose and older skins get supported frames', async t => {
  const [{ baselineForRun, poseFrame, skinPose }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/motion.ts']);
  for (const status of ['running', 'releasing']) assert.equal(baselineForRun(status), 'working');
  assert.equal(baselineForRun('waiting'), 'waiting');
  for (const status of [undefined, 'completed', 'cancelled', 'failed', 'indeterminate', 'releaseFailed']) {
    assert.equal(baselineForRun(status), 'rest');
  }
  for (const [activity, pose, frames] of [['working', 'alert', [0, 1]], ['waiting', 'look', [1, 2]]]) {
    assert.deepEqual(skinPose(activity), { pose, activity });
    for (const id of ['feiwan', 'jiangyuan', 'ahuang', 'sixi', 'huajuan', 'custom']) {
      const samples = new Set([0, 650, 1300, 1700, 2500, 3300].map(ms => poseFrame(id, activity, ms, false)));
      assert.deepEqual([...samples].sort(), frames);
      assert.equal(poseFrame(id, activity, 0, true), poseFrame(id, activity, 90000, true));
    }
  }
  for (const pose of ['rest', 'alert', 'look', 'sleep', 'happy', 'travel', 'play', 'scratch']) {
    assert.deepEqual(skinPose(pose), { pose });
  }
});

test('the selected octopuses keep stored skin choices and separate input, work, waiting and scratching artwork', async t => {
  const [{ BUILTIN_PETS, canonicalPetSelection }, { atlasCell }] = await loadGuiModules(t, [
    '/src/ui-plugins/composer-pet/catalog.ts', '/src/ui-plugins/composer-pet/motion.ts',
  ]);
  assert.deepEqual(BUILTIN_PETS, ['feiwan', 'jiangyuan', 'ahuang', 'sixi', 'huajuan']);
  for (const id of ['feiwan', 'jiangyuan']) {
    for (const suffix of ['', '-beard', '-beard-hands']) assert.equal(canonicalPetSelection(id + suffix), id);
    for (const frame of [0, 1, 2]) {
      assert.deepEqual(atlasCell(id, 'alert', frame), { sheet: 'typing', row: 0, col: frame, cols: 3, rows: 1 });
      assert.deepEqual(atlasCell(id, 'scratch', frame), { sheet: 'play', row: 1, col: frame, cols: 3, rows: 4 });
    }
    for (const frame of [0, 1]) {
      assert.deepEqual(atlasCell(id, 'alert', frame, 'working'), { sheet: 'base', row: 1, col: frame, cols: 2, rows: 5 });
      assert.deepEqual(atlasCell(id, 'look', frame + 1, 'waiting'), { sheet: 'base', row: 4, col: frame, cols: 2, rows: 5 });
    }
    for (const [suffix, width, height] of [['',240,500], ['-typing',360,100], ['-play',360,400]]) {
      const png = await readFile(new URL('../src/ui-plugins/composer-pet/sprites/' + id + suffix + '.png', import.meta.url));
      assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [width,height]);
    }
  }
  for (const choice of ['off', 'ahuang', 'plugin:feiwan-beard', 'new-pet']) assert.equal(canonicalPetSelection(choice), choice);
  assert.equal(atlasCell('ahuang', 'alert', 1).sheet, 'base');
});
