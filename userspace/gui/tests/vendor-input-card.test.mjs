import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModule } from './gui-projection-contract.mjs';

const source = '/src/components/collaboration/VendorInputCard.tsx';
const request = {
  status: 'pending', kind: 'confirmation', allowFreeform: false,
  interactionId: 'question-4', vendorSessionId: 'member-session', vendorTurnId: 'reply-2',
  vendorRequestId: 7, scopeSessionId: 'owner', taskId: 'task', attemptId: 'attempt', memberId: 'member',
};
const html = (component, kind, question, language = 'en-US') => renderToStaticMarkup(createElement(component, {
  projectId: 'project', member: 'QA', kind, language, question,
}));

test('member approvals keep the actual operation, offered choices and original request', async t => {
  const { VendorInputCard } = await loadGuiModule(t, source);
  const command = {
    ...request, options: [{id:'decline', label:'Decline'}],
    prompt: 'Run command\ncommand: pnpm test 中文\ncwd: /data/report\nreason: Verify CSV\nitemId: backend-only',
  };
  const original = structuredClone(command);
  for (const language of ['en-US', 'zh-CN']) {
    const card = html(VendorInputCard, 'codex', command, language);
    assert.match(card, /local-agent__decision-card/);
    for (const fact of ['pnpm test 中文', '/data/report', 'Verify CSV', 'Decline']) assert.ok(card.includes(fact));
    assert.equal((card.match(/<button/g) ?? []).length, 1);
    assert.doesNotMatch(card, /backend-only|itemId:|Allow once|<textarea/);
    const history = html(VendorInputCard, 'codex', {...command, status:'answered', response:'decline'}, language);
    assert.match(history, /Decline/);
    assert.doesNotMatch(history, /backend-only|<button|<textarea/);
  }
  assert.deepEqual(command, original);
  const files = html(VendorInputCard, 'codex', {...command,
    prompt: 'Apply file changes\ngrantRoot: /workspace/atlas\nitemId: backend-only',
    options: [{id:'accept', label:'Allow once'}, ...command.options]});
  assert.ok(files.includes('/workspace/atlas'));
  assert.match(files, /Decline.*Allow once/);
  assert.doesNotMatch(files, /backend-only/);
  const dsh = html(VendorInputCard, 'dsh', {...request, prompt: 'Read template\n/template.csv\n/报告.csv',
    options: [{id:'custom-scope', label:'Permit this read'}, {id:'reject', label:'Reject once'}]});
  for (const fact of ['Read template', '/template.csv', '/报告.csv', 'custom-scope', 'Permit this read', 'Reject once']) {
    assert.ok(dsh.includes(fact));
  }
  assert.doesNotMatch(dsh, /<textarea|Allow once/);
});

test('Pi confirmations and Codex questions use the standard question card with the offered input contract', async t => {
  const { VendorInputCard } = await loadGuiModule(t, source);
  const choice = {...request, prompt:'Use CSV?', options:[{id:'yes', label:'Yes'}, {id:'no', label:'No'}]};
  const confirm = html(VendorInputCard, 'pi', choice);
  assert.match(confirm, /local-agent__question-card/);
  assert.match(confirm, /Yes.*No/);
  assert.doesNotMatch(confirm, /local-agent__decision-card|<textarea|question-skip/);
  const question = {...request, kind:'question', prompt:'Use UTF-8?', options:[
    {id:'utf-8', label:'UTF-8', description:'Plain CSV 中文'},
  ]};
  const freeform = html(VendorInputCard, 'codex', {...question, allowFreeform:true});
  assert.match(freeform, /local-agent__question-card/);
  assert.match(freeform, /Plain CSV 中文/);
  assert.match(freeform, /<textarea/);
  assert.doesNotMatch(html(VendorInputCard, 'codex', question), /<textarea|question-skip/);
});

test('multiline commands retain lines that look like structured approval fields', async t => {
  const { VendorInputCard } = await loadGuiModule(t, source);
  const command = 'cat <<EOF\ncommand: hello\ncwd: keep-this-line\nitemId: literal\nEOF';
  const output = html(VendorInputCard, 'codex', { ...request, options:[{id:'decline', label:'Decline'}],
    prompt: 'Run command\ncommand: '+command+'\ncwd: /actual\nitemId: backend-only' });
  assert.match(output, /command: hello\ncwd: keep-this-line\nitemId: literal\nEOF/);
  assert.match(output, /\/actual/);
  assert.doesNotMatch(output, /backend-only/);
});
