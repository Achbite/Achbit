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
