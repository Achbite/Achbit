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
