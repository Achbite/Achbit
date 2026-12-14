import test from 'node:test';
import assert from 'node:assert/strict';
import { appendSkillReferences, scopedCheckpoint, scopeSkillReminders, skillScopeInputs } from '../dist/local-agent/skillDiscovery.js';

const project = {workspaceId:'workspace:a',displayName:'project'};
const ref = (scope, desc=scope) => ({uri:`plugin://build-${scope}@project`,displayName:'build',shortDescription:desc,workspaceId:project.workspaceId,path:`${scope}/SKILL.md`});
const observed = (n, refs) => ({type:'run.tools.prepared',sequence:n,eventId:`event:${n}`,runId:'run:1',payload:{toolView:{skillReferences:refs}}});
const view = (refs,files=true) => ({refs,files,activate:true,bindings:[project]});

test('checkpoint restores only prior, currently applicable descriptors, independently of natural language',()=>{
  const a=ref('a'),b=ref('b'),events=[observed(2,[a]),observed(8,[b]),observed(11,[a])];
  assert.match(scopedCheckpoint(events,2,view([a,b])),/a\/SKILL/);
  assert.doesNotMatch(scopedCheckpoint(events,2,view([a,b])),/b\/SKILL/);
  assert.equal(scopedCheckpoint(events,8,view([ref('a','changed')])), '');
  assert.equal(scopedCheckpoint(events,11,view([a],false)), '');
  assert.equal(scopedCheckpoint(events,11,view([])), '');
  assert.equal((scopedCheckpoint(events,11,view([a])).match(/a\/SKILL/g) || []).length,1);
});

test('pure discoveries use only new data messages and a returning sibling can become current again',()=>{
  const a=ref('a'),b=ref('b'), facts=[observed(1,[a]),observed(2,[a]),observed(3,[b]),observed(4,[a])];
  const messages=[],frozen=new Map();
  for(let i=0;i<facts.length;i++){
    const inputs=facts.slice(0,i+1);appendSkillReferences(messages,inputs,view(facts[i].payload.toolView.skillReferences),frozen);
    for(const m of messages)frozen.set(m.contributionId,m);
  }
  assert.deepEqual(messages.map(m=>[m.message.role,m.sourceSequence]),[['user',1],['user',3],['user',4]]);
  assert.match(messages[2].message.content,/a\/SKILL/);
  const none=[];appendSkillReferences(none,facts,view([a],false),new Map());assert.deepEqual(none,[]);
});

test('attached input resources and failed or reviewer reads are not verified project sources',()=>{
  const attachment={type:'session.directory-index.attached',payload:{workspaceBinding:{workspaceId:'attachment'},commandId:'user:1'}};
  const explicit={type:'session.directory-index.attached',payload:{workspaceBinding:{workspaceId:'workspace:added'},commandId:'attach:1'}};
  const read=(id,outcome,output={verifiedProjectPath:'nested/src.txt'})=>({type:'tool.completed',callId:id,payload:{record:{toolName:'fs.read',outcome,output,preparedEffect:{workspaceId:project.workspaceId,origin:'coreBuiltin'}}}});
  const turn=(purpose,ids)=>({type:'provider.turn.settled',payload:{purpose,outcome:'completed',orderedCallIds:ids}});
  const e=[{type:'input.accepted',payload:{commandId:'user:1'}},attachment,explicit,read('ok','completed'),read('other','completed'),read('denied','denied'),turn('agent',['other','denied','ok']),turn('approvalReview',['review']), read('external-manual','completed',{content:'Product docs'}), turn('agent',['external-manual'])];
  assert.deepEqual(skillScopeInputs(e,[project]),{skillSourceBindingIds:[project.workspaceId,'workspace:added'],skillReadCallIds:['other','ok']});
});

test('saved pointers are scoped once at the newest checkpoint, leaving both summaries and user text intact', () => {
  const a = ref('a'), b = ref('b');
  const label = 'Skill references (choose by summary; open an entry as needed):';
  const original = scopedCheckpoint([observed(1,[a,b])],1,view([a,b])).replace('Skill references:',label);
  const part = n => ({contributionId:'context-checkpoint:'+n, contributionKind:'contextProviders',
    message:{role:'user',content:original+'\n\nOriginal Session events '+n+'\n\nEarlier conversation summary:\nPart '+n}});
  const first = part(1), second = part(2);
  const user = {contributionId:'message:human',contributionKind:'journalMessages',message:{role:'user',content:original}};
  const views = [first, second, user];
  scopeSkillReminders(views,view([a]));
  assert.equal(views[0].message.content,'Original Session events 1\n\nEarlier conversation summary:\nPart 1');
  assert.match(views[1].message.content,/^Skill references:\n.*a\/SKILL\.md.*\n\nOriginal Session events 2\n\nEarlier conversation summary:\nPart 2$/);
  assert.doesNotMatch(views[1].message.content,/b\/SKILL|open an entry/);
  assert.equal(views[2].message.content,original);
  assert.deepEqual([first,second],[part(1),part(2)]);
  scopeSkillReminders(views,view([],false));
  assert.equal(views[1].message.content,'Original Session events 2\n\nEarlier conversation summary:\nPart 2');
});
