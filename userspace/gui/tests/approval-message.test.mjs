import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModule } from './gui-projection-contract.mjs';

const approval = {runId:'run:one',callId:'call:read',approvalId:'approval:read',preview:{summary:'Read fixture'}};
const base = {conversationKey:'session:one',pendingApproval:approval,pendingPlan:null,pendingInteraction:null};
test('writing a message is a separate view of a specific approval; it never displays or answers the concurrent text decision', async t => {
  const {composerDecisionView} = await loadGuiModule(t, '/src/components/local-agent/composerDecisions.ts');
  for (const text of [{}, {pendingPlan:{planId:'p',revision:1}}, {pendingInteraction:{interactionId:'q'}}]) {
    const c={...base,...text}, before=structuredClone(c), offered=composerDecisionView(c);
    assert.equal(offered.showApproval,true); assert.equal(typeof offered.messageViewKey,'string');
    const writing=composerDecisionView(c,offered.messageViewKey);
    assert.equal(writing.showMessage,true); assert.equal(writing.showApproval,false); assert.equal(writing.foregroundInteractionId,null);
    assert.deepEqual(c,before);
    for(const replacement of [{conversationKey:'other'}, {pendingApproval:{...approval,runId:'other'}}, {pendingApproval:{...approval,callId:'other'}}, {pendingApproval:{...approval,approvalId:'other'}}]) {
      const next=composerDecisionView({...c,...replacement},offered.messageViewKey);
      assert.equal(next.showMessage,false); assert.equal(next.showApproval,true);
    }
    if(text.pendingInteraction) assert.equal(composerDecisionView(c,offered.concurrentDecisionKey).foregroundInteractionId,'q');
  }
});

test('approval summaries localize the wrapper and retain commands, host reasons and custom warnings', async t => {
  const { approvalSummary } = await loadGuiModule(t, '/src/components/local-agent/ApprovalOperationDetails.tsx');
  const command = 'echo "{1} 测试"\necho done';
  const reason = 'Need {0}';
  const preview = {
    operation: { toolName: 'bash', executionScope: 'host', arguments: { command, requestHostPermission: reason } },
    logicalTargets: ['.'], summary: 'With host user permissions: Run bash: ' + command + '\n' + reason,
  };
  const chinese = '以宿主用户权限执行 bash：' + command + '\n' + reason;
  assert.equal(approvalSummary(preview, 'zh-CN'), chinese);
  assert.equal(approvalSummary({ ...preview, summary: chinese }, 'en-US'), preview.summary);
  assert.equal(approvalSummary({ ...preview, summary: 'custom' }, 'zh-CN'), 'custom');
  assert.equal(approvalSummary({ summary: chinese }, 'en-US'), chinese);
  const read = { logicalTargets: ['a', 'b'], summary: 'Run fs.read: a, b', operation: { toolName: 'fs.read', arguments: {} } };
  assert.equal(approvalSummary(read, 'zh-CN'), '执行 fs.read：a, b');
});

test('GitHub connection details localize the guidance and preserve original arguments and legacy warnings', async t => {
  const { ApprovalOperationDetails } = await loadGuiModule(t, '/src/components/local-agent/ApprovalOperationDetails.tsx');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const command = 'achbit-cli plugins github login';
  const preview = {
    reviewPolicy: { githubConnection: true }, effects: ['network'], logicalTargets: ['https://api.github.com'],
    operation: { toolName: 'github.search', arguments: { query: 'original {0}', kind: 'code' } },
    summary: 'Run github.search: https://api.github.com',
  };
  const render = (language, overrides = {}, readOnly = false) => renderToStaticMarkup(createElement(ApprovalOperationDetails, {
    language, inline: true, readOnly, preview: { ...preview, ...overrides },
  }));
  for (const [language, guidance, action, effect] of [
    ['zh-CN', '连接 GitHub', '执行 github.search：https://api.github.com', '网络读取'],
    ['en-US', 'Connect GitHub', preview.summary, 'Network read'],
  ]) {
    const html = render(language);
    for (const fact of [guidance, action, effect, 'original {0}']) assert.ok(html.includes(fact), html);
    assert.equal(html.split(command).length, 2, html);
    assert.ok(!render(language, { reviewPolicy: {} }).includes(command));
    const legacy = 'Connect GitHub in Settings or run ' + command + '. Warning {1}. ' + preview.summary;
    const old = render(language, { summary: legacy });
    assert.ok(old.includes(legacy));
    assert.equal(old.split(command).length, 2);
    const stale = render(language, {}, true);
    assert.ok(stale.includes(preview.summary) && stale.includes('original {0}'));
    assert.ok(!stale.includes(command));
    assert.ok(render(language, { summary: legacy }, true).includes(legacy));
  }
});

test('only exact per-call plugin setup previews localize the official action and target', async t => {
  const { approvalSummary, pluginSetupSummary } = await loadGuiModule(t, '/src/components/local-agent/ApprovalOperationDetails.tsx');
  for (const [toolName, target, registrationId, english, chinese] of [
    ['plugin.install', 'official-market:', 'native:achbit-pdf', /Download PDF Reader.*official marketplace/, /官方市场.*PDF 阅读.*安装/],
    ['plugin.enable', 'official-plugin:', 'native:achbit-arxiv', /Enable.*arXiv/, /启用.*arXiv/],
  ]) {
    const operation = { toolName, arguments: { registrationId } };
    const preview = { operation, effects: ['external'], logicalTargets: [target + registrationId],
      summary: 'Run ' + toolName + ': ' + target + registrationId };
    assert.match(approvalSummary(preview, 'en-US'), english);
    assert.match(approvalSummary(preview, 'zh-CN'), chinese);
    for (const change of [
      { summary: 'Custom warning' }, { logicalTargets: [target + 'other'] }, { effects: ['external', 'process'] },
      { operation: { ...operation, arguments: { registrationId, extra: true } } }, { authorizationScopes: ['runCommand'] },
    ]) {
      const altered = { ...preview, ...change };
      assert.equal(pluginSetupSummary(altered, 'zh-CN'), undefined);
      assert.equal(approvalSummary(altered, 'en-US'), altered.summary);
    }
  }
});
