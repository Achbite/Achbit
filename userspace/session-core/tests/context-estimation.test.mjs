import assert from 'node:assert/strict';
import test from 'node:test';
import { automaticCompactionCutoff, estimateContextInput, pressureCompactionCutoff } from '../dist/local-agent/compaction.js';
import { emptySessionState } from '../dist/local-agent/reducer.js';
import { conversationBudget, fitsReviewBudget, requestOutputLimit } from '../dist/local-agent/contextBudget.js';
import { decodeProviderRuntime } from '../dist/local-agent/ports/runtimeDecoders.js';
import { SessionConfigurationRegistry } from '../dist/local-agent/sessionConfiguration.js';
import { runtimeSnapshot } from './local-agent-fixtures.mjs';

// Pure component fixtures: no Provider, transport, live Session or summary call.
function estimationFixture({ priorUnits = 1_577_493, units = 1_584_125, inputTokens = 286_771 } = {}) {
  const sessionId = 'session:estimate', previousRun = 'run:previous', runId = 'run:next';
  const options = { contextWindowTokens: 1_050_000, maxOutputTokens: 128_000, apiSurface: 'responses',
    contextManagement: { enabled: true, thresholdTokens: 500_000 } };
  const previous = runtimeSnapshot(previousRun, options), runtime = runtimeSnapshot(runId, options);
  previous.provider.providerRuntimeRef = 'provider-runtime:previous';
  runtime.provider.providerRuntimeRef = 'provider-runtime:next';
  previous.provider.inputTokenCalibrationKey = runtime.provider.inputTokenCalibrationKey = 'input-token-calibration:fixture';
  const receiptFor = (providerRequestId, requestShapeUnits) => ({
    providerRequestId, purpose: 'agent', responseConstraint: 'normal', dynamicInstructionBytes: 0,
    messages: [], tools: [], workspaceBindings: [],
    partitions: [{ kind: 'journalMessages', itemCount: 1, requestShapeUnits }],
  });
  const prior = { ...receiptFor('request:previous', priorUnits), runId: previousRun, sequence: 3, createdAt: '3' };
  const receipt = receiptFor('request:next', units);
  const usage = { providerRequestId: prior.providerRequestId, providerRuntimeRef: previous.provider.providerRuntimeRef,
    runId: previousRun, sequence: 4, updatedAt: '4', contextWindowTokens: 1_050_000,
    inputTokens, outputTokens: 100, cacheReadInputTokens: inputTokens, cacheMissInputTokens: 0 };
  const events = [
    { sequence: 1, type: 'message.committed', payload: { messageId: 'message:previous', role: 'user', content: 'Prior task.' } },
    { sequence: 2, type: 'run.started', runId: previousRun,
      payload: { inputMessageId: 'message:previous', runtimeSnapshot: previous } },
    { sequence: 3, type: 'context.composed', runId: previousRun, payload: prior },
    { sequence: 4, type: 'context.updated', runId: previousRun, payload: usage },
    { sequence: 5, type: 'message.committed', payload: { messageId: 'message:next', role: 'user', content: 'Next task.' } },
    { sequence: 6, type: 'run.started', runId, payload: { inputMessageId: 'message:next', runtimeSnapshot: runtime } },
  ];
  const state = emptySessionState(sessionId);
  Object.assign(state, { revision: 6, contextUsage: usage, contextCompositions: [prior],
    runRuntimeSnapshots: { [previousRun]: previous, [runId]: runtime } });
  state.tokenUsage.inputTokens = 51_197_542;
  return { snapshot: { events, state }, previous, runtime, receipt, prior, usage, runId };
}

function automatic(fixture, boundary = 'nextRun') {
  return automaticCompactionCutoff(fixture.snapshot, fixture.runId, fixture.receipt, fixture.runtime,
    fixture.runtime.contextManagement, boundary);
}

test('same resolved model keeps calibrated input across new runtime identities instead of crossing 500k', () => {
  const f = estimationFixture();
  assert.notEqual(f.previous.provider.providerRuntimeRef, f.runtime.provider.providerRuntimeRef);
  assert.equal(Math.ceil(f.receipt.partitions[0].requestShapeUnits / 3), 528_042);
  assert.equal(estimateContextInput(f.snapshot, f.receipt, f.runtime), 287_977);
  assert.equal(automatic(f), null, 'a new run must not inflate ~287k actual input into a >500k estimate');
  assert.equal(automatic(f, 'idle'), null);
  const restored = JSON.parse(JSON.stringify(f.snapshot));
  assert.equal(estimateContextInput(restored, f.receipt, f.runtime), 287_977, 'calibration uses frozen journal facts');
});

test('500k remains an estimated next-input threshold including cached tokens, not cumulative billing', () => {
  for (const [units, expected, cutoff] of [[2_999_994, 499_999, null], [3_000_000, 500_000, 4], [3_000_006, 500_001, 4]]) {
    const f = estimationFixture({ priorUnits: 3_000_000, inputTokens: 500_000, units });
    assert.equal(f.usage.cacheMissInputTokens, 0, 'even fully cached input counts toward context capacity');
    assert.equal(estimateContextInput(f.snapshot, f.receipt, f.runtime), expected);
    assert.equal(automatic(f), cutoff, `next-run estimate ${expected}`);
    assert.equal(automatic(f, 'idle'), cutoff === null ? null : 6, `idle estimate ${expected}`);
  }
});

test('same-run calibration still works when no cross-run calibration key is supplied', () => {
  const f = estimationFixture();
  delete f.previous.provider.inputTokenCalibrationKey;
  delete f.runtime.provider.inputTokenCalibrationKey;
  f.runtime.provider.providerRuntimeRef = f.usage.providerRuntimeRef;
  assert.equal(estimateContextInput(f.snapshot, f.receipt, f.runtime), 287_977);
});

test('changed accounting identity, window or missing cross-run evidence cannot borrow old calibration', () => {
  const cases = [
    ['different model or endpoint', f => { f.runtime.provider.inputTokenCalibrationKey = 'input-token-calibration:other'; }],
    ['missing current key', f => { delete f.runtime.provider.inputTokenCalibrationKey; }],
    ['missing previous key', f => { delete f.previous.provider.inputTokenCalibrationKey; }],
    ['missing previous snapshot', f => { delete f.snapshot.state.runRuntimeSnapshots[f.usage.runId]; }],
    ['usage belongs to another runtime', f => { f.previous.provider.providerRuntimeRef = 'provider-runtime:unrelated'; }],
    ['changed model window', f => { f.runtime.provider.contextWindowTokens = 1_000_000; }],
  ];
  for (const [label, change] of cases) {
    const f = estimationFixture();
    change(f);
    assert.equal(estimateContextInput(f.snapshot, f.receipt, f.runtime), 528_042, label);
  }
});

test('first requests, unavailable baselines and post-checkpoint input retain the existing conservative estimate', () => {
  for (const change of [
    f => { f.snapshot.state.contextUsage = null; },
    f => { f.snapshot.state.contextCompositions = []; },
    f => { f.prior.partitions[0].requestShapeUnits = 0; },
    f => { f.snapshot.events.push({ sequence: 7, type: 'context.compacted', payload: { coveredThroughSequence: 4 } }); },
  ]) {
    const f = estimationFixture();
    change(f);
    assert.equal(estimateContextInput(f.snapshot, f.receipt, f.runtime), 528_042);
  }
  const f = estimationFixture();
  f.snapshot.events.unshift({ sequence: 0, type: 'context.compacted', payload: { coveredThroughSequence: 0 } });
  assert.equal(estimateContextInput(f.snapshot, f.receipt, f.runtime), 287_977,
    'a measurement newer than a checkpoint may calibrate subsequent requests');
});

test('pressure compaction uses the calibrated input plus output reserve even with automatic management disabled', () => {
  for (const [inputTokens, cutoff] of [[921_999, null], [922_000, 4]]) {
    const f = estimationFixture({ priorUnits: 6_000_000, units: 6_000_000, inputTokens });
    f.runtime.contextManagement.enabled = false;
    assert.equal(automatic(f), null);
    assert.equal(estimateContextInput(f.snapshot, f.receipt, f.runtime), inputTokens);
    assert.equal(pressureCompactionCutoff(f.snapshot, f.runId, f.receipt, f.runtime), cutoff);
  }
});

test('a large model output ceiling does not compact a quarter-full window after tool results', () => {
  const f = estimationFixture({ priorUnits: 390_358, units: 390_358 + 73_828, inputTokens: 109_031 });
  for (const provider of [f.runtime.provider, f.previous.provider]) {
    Object.assign(provider, { contextWindowTokens: 512_000, maxOutputTokens: 384_000 });
  }
  Object.assign(f.usage, { contextWindowTokens: 512_000, outputTokens: 801, cacheReadInputTokens: 108_800, cacheMissInputTokens: 231 });
  assert.equal(estimateContextInput(f.snapshot, f.receipt, f.runtime), 129_652);
  assert.equal(automatic(f), null);
  assert.equal(pressureCompactionCutoff(f.snapshot, f.runId, f.receipt, f.runtime), null);
});

test('fixed summary limits fit the remaining window and never allow an oversized input', () => {
  const budget = conversationBudget({ contextWindowTokens: 2_000, maxOutputTokens: 200 });
  assert.equal(requestOutputLimit(budget, 200, 1_950), 0, 'ordinary requests keep their full reserve');
  assert.equal(requestOutputLimit(budget, 200, 1_950, true), 50);
  assert.equal(requestOutputLimit(budget, 200, 2_000, true), 0);
  assert.equal(requestOutputLimit(budget, 200, 2_001, true), 0);
  const f = estimationFixture({ priorUnits: 3_440, units: 4_056, inputTokens: 1_850 });
  Object.assign(f.runtime.provider, { contextWindowTokens: 2_000, maxOutputTokens: 200 });
  f.usage.contextWindowTokens = 2_000;
  assert.ok(estimateContextInput(f.snapshot, f.receipt, f.runtime) > 2_000);
  const handoff = { ...f.receipt, purpose: 'contextCompaction', responseConstraint: 'answerOnly', partitions: [
    { kind: 'journalMessages', requestShapeUnits: 344 },
    { kind: 'sessionControls', requestShapeUnits: 3_712 },
  ] };
  assert.equal(estimateContextInput(f.snapshot, handoff, f.runtime), 1_423);
  handoff.partitions[0].requestShapeUnits = 6_003;
  const oversized = estimateContextInput(f.snapshot, handoff, f.runtime);
  assert.ok(oversized > budget.capacity);
  assert.equal(requestOutputLimit(budget, 200, oversized, true), 0);
});

test('pressure and explicit ratios use the soft target while request limits respect capacity', async t => {
  const registry = new SessionConfigurationRegistry();
  const ports = await registry.create(registry.resolve(undefined,
    { compaction: { id: 'summary', parameters: { pressureRatio: 0.8 } } }, true));
  t.after(() => ports.dispose());
  for (const [inputTokens, cutoff] of [[460_799, null], [460_800, null], [499_999, null], [500_000, 4], [500_001, 4]]) {
    const f = estimationFixture({ priorUnits: 1, units: 1, inputTokens });
    for (const provider of [f.runtime.provider, f.previous.provider]) {
      Object.assign(provider, { contextWindowTokens: 1_000_000, contextTargetTokens: 512_000, maxOutputTokens: 384_000 });
    }
    f.usage.contextWindowTokens = 1_000_000;
    f.usage.outputTokens = 0;
    f.runtime.contextManagement.enabled = false;
    assert.equal(automatic(f), null);
    assert.equal(pressureCompactionCutoff(f.snapshot, f.runId, f.receipt, f.runtime), cutoff);
    assert.equal(ports.compaction.pressureCutoff(f.snapshot, f.runId, f.receipt, f.runtime), 4);
    const provider = decodeProviderRuntime(f.runtime.provider);
    assert.equal(provider.contextTargetTokens, 512_000);
    for (const contextTargetTokens of [0, 384_000, 1_000_000, 512_000.1]) {
      assert.throws(() => decodeProviderRuntime({ ...provider, contextTargetTokens }), /provider_runtime_snapshot_invalid/);
    }
    const budget = conversationBudget(provider);
    assert.equal(requestOutputLimit(budget, 384_000, 512_001), 384_000);
    assert.equal(requestOutputLimit(budget, 384_000, 563_200), 384_000);
    assert.equal(requestOutputLimit(budget, 384_000, 600_000), 384_000);
    assert.equal(requestOutputLimit(budget, 384_000, 700_000), 300_000);
    assert.equal(requestOutputLimit(budget, 384_000, 1_000_000), 0);
    assert.equal(requestOutputLimit(budget, 384_000, 999_999, true), 0);
    const restricted = conversationBudget(provider, 512_000);
    assert.equal(requestOutputLimit(restricted, 384_000, 512_001), 0);
    assert.equal(requestOutputLimit(restricted, 384_000, 475_000, true), 11_400);
  }
});

test('Codex keeps the daily pressure point but can fit a larger handoff in its catalog window', () => {
  const route = { contextWindowTokens: 872_000, minimumOutputTokens: 128_000, maxOutputTokens: 128_000 };
  const daily = conversationBudget({ ...route, contextTargetTokens: 512_000 });
  assert.equal(daily.pressureAt, 500_000);
  assert.equal(requestOutputLimit(daily, 128_000, 385_063), 128_000);
  assert.equal(requestOutputLimit(daily, 128_000, 499_999), 128_000);
  assert.equal(requestOutputLimit(daily, 128_000, 744_000), 128_000);
  assert.equal(requestOutputLimit(daily, 128_000, 744_001), 0);
  assert.equal(requestOutputLimit(daily, 128_000, 389_346, true), 128_000);
  assert.equal(requestOutputLimit(conversationBudget(route, 512_000), 128_000, 389_346, true), 0);
  const full = conversationBudget(route);
  assert.equal(full.pressureAt, 744_000);
  assert.equal(requestOutputLimit(full, 128_000, 743_999), 128_000);
  assert.equal(requestOutputLimit(full, 128_000, 744_000), 0);
  assert.equal(requestOutputLimit(full, 128_000, 744_000, true), 128_000);
  assert.equal(requestOutputLimit(full, 128_000, 744_001, true), 0);
});

test('a smaller output budget cannot bypass a direct provider input limit', () => {
  const f = estimationFixture();
  const provider = decodeProviderRuntime({ ...f.runtime.provider, maxOutputTokens: 8_000, maxInputTokens: 922_000 });
  assert.equal(provider.maxInputTokens, 922_000);
  for (const maxInputTokens of [0, 1.2, 1_050_001, null]) {
    assert.throws(() => decodeProviderRuntime({ ...provider, maxInputTokens }), /provider_runtime_snapshot_invalid/);
  }
  const budget = conversationBudget(provider);
  assert.equal(budget.pressureAt, 922_001);
  for (const summary of [false, true]) {
    assert.equal(requestOutputLimit(budget, 8_000, 922_000, summary), 8_000);
    assert.equal(requestOutputLimit(budget, 8_000, 922_001, summary), 0);
  }
  assert.equal(fitsReviewBudget(provider, 922_000), true);
  assert.equal(fitsReviewBudget(provider, 922_001), false);
  assert.equal(requestOutputLimit(conversationBudget(provider, 512_000), 8_000, 512_000, true), 0);
});

test('pressure and request admission respect the output floor of the captured route', () => {
  const f = estimationFixture({ priorUnits: 1, units: 1, inputTokens: 14_176 });
  for (const provider of [f.runtime.provider, f.previous.provider]) {
    Object.assign(provider, { contextWindowTokens: 16_000, maxOutputTokens: 4_096, minimumOutputTokens: 1_025 });
  }
  f.usage.contextWindowTokens = 16_000;
  const provider = decodeProviderRuntime(f.runtime.provider);
  assert.equal(provider.minimumOutputTokens, 1_025);
  for (const minimumOutputTokens of [0, 1.2, 4097, null]) {
    assert.throws(() => decodeProviderRuntime({ ...provider, minimumOutputTokens }), /provider_runtime_snapshot_invalid/);
  }
  const manual = conversationBudget(provider);
  assert.equal(pressureCompactionCutoff(f.snapshot, f.runId, f.receipt, f.runtime), 4);
  assert.equal(requestOutputLimit(manual, 4096, 14_175), 1025);
  for (const tokens of [14_176, 14_400, 14_500]) {
    assert.equal(requestOutputLimit(manual, 4096, tokens), 0);
    assert.equal(requestOutputLimit(manual, 4096, tokens, true), 0);
  }
  const fixed = conversationBudget({ contextWindowTokens: 512_000, maxOutputTokens: 128_000, minimumOutputTokens: 128_000 });
  assert.equal(requestOutputLimit(fixed, 128_000, 300_000), 128_000);
  assert.equal(requestOutputLimit(fixed, 128_000, 440_000), 0);
  assert.equal(requestOutputLimit(fixed, 128_000, 440_000, true), 0);
  assert.equal(requestOutputLimit(fixed, 128_000, 384_000, true), 128_000);
});

test('daily pressure respects a completed response without using it as the next input estimate', () => {
  for (const [outputTokens, expected] of [[99_999, null], [100_000, 4], [100_001, 4], [128_000, 4]]) {
    const f = estimationFixture({ priorUnits: 1, units: 1, inputTokens: 400_000 });
    f.runtime.contextManagement.enabled = false;
    Object.assign(f.runtime.provider, { contextTargetTokens: 512_000, maxInputTokens: 922_000 });
    Object.assign(f.previous.provider, { contextTargetTokens: 512_000, maxInputTokens: 922_000 });
    f.usage.outputTokens = outputTokens;
    assert.equal(estimateContextInput(f.snapshot, f.receipt, f.runtime), 400_000);
    assert.equal(pressureCompactionCutoff(f.snapshot, f.runId, f.receipt, f.runtime), expected);
    f.runtime.provider.inputTokenCalibrationKey = 'different-route';
    assert.equal(pressureCompactionCutoff(f.snapshot, f.runId, f.receipt, f.runtime), null);
    f.runtime.provider.inputTokenCalibrationKey = f.previous.provider.inputTokenCalibrationKey;
    f.snapshot.events.push({ type: 'context.compacted', sequence: 7, payload: { coveredThroughSequence: 3 } });
    assert.equal(pressureCompactionCutoff(f.snapshot, f.runId, f.receipt, f.runtime), null);
  }
});

test('a million token target accounts for direct input limits, large adaptive outputs and fixed floors', () => {
  const api = conversationBudget({ contextTargetTokens: 1_000_000, contextWindowTokens: 1_050_000,
    maxInputTokens: 922_000, maxOutputTokens: 128_000 });
  assert.equal(api.pressureAt, 922_000);
  assert.equal(requestOutputLimit(api, 128_000, 921_999), 128_000);
  assert.equal(requestOutputLimit(api, 128_000, 922_000, true), 128_000);
  assert.equal(requestOutputLimit(api, 128_000, 922_001, true), 0);
  const large = conversationBudget({ contextWindowTokens: 1_000_000, maxOutputTokens: 384_000 });
  assert.equal(large.pressureAt, 900_000);
  assert.equal(requestOutputLimit(large, 384_000, 600_000), 350_000);
  assert.equal(requestOutputLimit(large, 384_000, 899_999), 50_001);
  assert.equal(requestOutputLimit(large, 384_000, 950_000, true), 0);
  const fixed = conversationBudget({ contextWindowTokens: 872_000, maxOutputTokens: 128_000, minimumOutputTokens: 128_000 });
  assert.equal(fixed.pressureAt, 744_000);
});

test('a retained measurement can trigger one daily checkpoint but cannot cross accounting or summary boundaries', () => {
  const f = estimationFixture({ priorUnits: 2_552_298, units: 2_552_298, inputTokens: 386_976 });
  const { snapshot, usage, runId, receipt, runtime } = f;
  snapshot.state.inputCalibration = usage;
  snapshot.state.contextUsage = null;
  runtime.provider.contextTargetTokens = 512_000;
  const pressure = () => pressureCompactionCutoff(snapshot, runId, receipt, runtime);
  assert.equal(estimateContextInput(snapshot, receipt, runtime), 386_976);
  assert.equal(automatic(f), null);
  assert.equal(pressure(), null);
  usage.outputTokens = 113_024;
  assert.equal(pressure(), 4, 'the last measured input plus output reached 500k');
  assert.equal(estimateContextInput(snapshot, receipt, runtime), 386_976, 'replayed output is not counted twice');
  const shorter = { ...receipt, partitions: [{ kind: 'journalMessages', requestShapeUnits: 900 }] };
  const estimate = () => estimateContextInput(snapshot, shorter, runtime);
  const key = runtime.provider.inputTokenCalibrationKey;
  runtime.provider.inputTokenCalibrationKey = 'input-token-calibration:other';
  assert.equal(estimate(), 300);
  runtime.provider.inputTokenCalibrationKey = key;
  assert.equal(estimate(), 137);
  snapshot.events.push({ type: 'context.compacted', sequence: 7, payload: { coveredThroughSequence: 4 } });
  assert.equal(estimate(), 300);
  assert.equal(pressure(), null);
});
