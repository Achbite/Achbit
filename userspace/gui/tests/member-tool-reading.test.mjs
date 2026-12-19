import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup as render } from 'react-dom/server';
import { loadGuiModules } from './gui-projection-contract.mjs';

const path = '/src/components/collaboration/';
const identity = {projectId:'P', scopeSessionId:'S', memberId:'A', taskId:'T', attemptId:'A1'};
const baseFact = {kind:'tool', sequence:1, itemId:'official-1', state:'completed', createdAt:'2026-12-05T07:10:00Z'};

test('waiting work folds with its own resumed delivery while unrelated work and human messages remain visible', async t => {
  const [{memberProcessFor}] = await loadGuiModules(t,[path+'memberReadingFlow.ts']);
  const waiting = {id:'wait',status:'waiting',startedAt:'2026-12-06T03:00:00Z',registration:{kind:'native'}};
  const final = {...waiting,id:'final',status:'succeeded',result:'实际答复',startedAt:'2026-12-06T03:04:00Z',completedAt:'2026-12-06T03:05:00Z'};
  const other = {...waiting,id:'unrelated'};
  const processFor = memberProcessFor([{kind:'assignment',task:{attempts:[waiting,final]}},
    {kind:'assignment',task:{attempts:[other]}}],new Map([['final',{attempt:{...final,startedAt:undefined,completedAt:undefined}}]]),null);
  const tools = attempt => ({kind:'tools',items:[{kind:'tool',attempt}]});
  assert.deepEqual(processFor(tools(waiting)),{id:'final',elapsedMs:300000});
  assert.deepEqual(processFor(tools(final)),processFor(tools(waiting)));
  assert.equal(processFor(tools(other)),undefined);
  assert.equal(processFor({kind:'reply',attempt:waiting,fact:{kind:'message',role:'user',source:'achbit.userInput',text:'补充要求'}}),undefined);
});
test('a mailbox checkpoint has its own fold even before its next attempt and never borrows the next final', async t => {
  const [{memberProcessFor},{ReaderProcessRows}] = await loadGuiModules(t,[
    path+'memberReadingFlow.ts','/src/components/local-agent/ConversationProcess.tsx']);
  const at=n=>new Date(Date.UTC(2026,11,7,0,0,n)).toISOString();
  const waiting={id:'wait',status:'waiting',replyTo:'mail-question',startedAt:at(1),completedAt:at(3),registration:{kind:'codex'}};
  const resumed={...waiting,id:'resume',status:'succeeded',result:'实际答复',startedAt:at(10),completedAt:at(13)};
  const active={...waiting,id:'active',status:'running'};
  const opens={kind:'assignment',key:'input',task:{attempts:[waiting,resumed,active]}};
  const context={kind:'reply',key:'first-note',attempt:waiting,fact:{kind:'message',role:'assistant',text:'准备发信'}};
  const tool=(attempt,fact=baseFact)=>({kind:'tools',key:attempt.id,items:[{kind:'tool',attempt,fact}]});
  const next={kind:'loopInput',key:'next'};
  const models=[opens,context,tool(waiting),next,tool(resumed),tool(active)];
  const fold=memberProcessFor(models,new Map(),null);
  assert.deepEqual(fold(context),{id:'wait',elapsedMs:2000});
  assert.deepEqual(fold(tool(waiting)),fold(context));
  assert.deepEqual(fold(tool(resumed)),{id:'resume',elapsedMs:3000});
  assert.equal(fold(tool(active)),undefined);
  assert.equal(fold({...context,fact:{...context.fact,role:'user'}}),undefined);
  assert.deepEqual(fold(tool(waiting,{...baseFact,vendorTurn:1})),fold(context));
  const pausedOnly=memberProcessFor([{...opens,task:{attempts:[waiting]}}],new Map(),null);
  assert.deepEqual(pausedOnly(tool(waiting)),fold(context));
  const html=render(createElement(ReaderProcessRows,{rows:models,processFor:fold,renderRow:row=>row.key,language:'zh-CN',sessionId:'s'}));
  assert.equal((html.match(/展开执行过程/g)??[]).length,2);
  assert.doesNotMatch(html,/>first-note</);
});

const makeRow = (Row, label, overrides = {}, language = 'zh-CN', target = identity) =>
  Row({fact:{...baseFact, label, ...overrides}, target, language, active:true});

test('mailbox actions appear as one localized business operation without a tool payload reader', async t => {
  const [{MemberToolRow}] = await loadGuiModules(t, [path + 'MemberToolRow.tsx']);
  for (const [label, language, caption] of [
    ['project_mailbox','zh-CN','使用项目邮箱'], ['mcp__achbit-member__project_mailbox','en-US','Use project mailbox'],
    ['projectSend','zh-CN','发送项目消息'], ['projectWait','en-US','Wait for a project message'],
  ]) {
    const html = render(makeRow(MemberToolRow, label, {
      text:'{"sessionId":"raw-private","text":"business-letter"}', commandPreview:'raw-command', state:'failed',
    }, language));
    assert.match(html, /data-member-tool="mailbox"/);
    assert.ok(html.includes(caption));
    assert.match(html, /data-status="failed"/);
    assert.doesNotMatch(html, /<details|raw-private|business-letter|raw-command|data-tool-part/);
  }
});

test('ordinary tool rows show recorded targets while full input and output stay behind a scoped reader', async t => {
  const [{MemberToolRow}, {RecordedTool}] = await loadGuiModules(t, [path + 'MemberToolRow.tsx',path + 'AttemptActivity.tsx']);
  for (const [label, op, caption] of [
    ['fs.read','read','已读取'], ['mcp__achbit-member__write_file','write','已写入'], ['commandExecution','shell','git status --short'], ['evidence.read','evidence','读取证据'],
  ]) {
    const row = makeRow(MemberToolRow, label, {text:'raw-notes',commandPreview:'git status --short',inputPreview:'docs/task.md'});
    assert.equal(row.type, RecordedTool);
    assert.deepEqual(row.props.target, {...identity,itemId:baseFact.itemId});
    const html = render(row);
    assert.match(html, /<details[^>]*><summary/);
    assert.ok(html.includes('data-member-tool="' + op + '"'));
    assert.ok(html.includes(caption));
    if (op === 'shell') assert.doesNotMatch(html,/执行命令/);
    else if (op === 'read' || op === 'write') {
      assert.match(html,/title="docs\/task\.md">task\.md</);
      assert.match(html,/member-tool-line__file/);
    }
    else assert.doesNotMatch(html,/git status|docs\/task\.md/);
    assert.doesNotMatch(html, /raw-notes|data-tool-part|<pre/);
  }
  const legacy = render(makeRow(MemberToolRow, 'bash', {commandPreview:'delayed-legacy-command'}, 'en-US',
    {projectId:'P',taskId:'T',attemptId:'A1'}));
  assert.doesNotMatch(legacy, /Run command/);
  assert.match(legacy,/delayed-legacy-command/);
  assert.doesNotMatch(legacy, /data-tool-part|<pre/);
  assert.doesNotMatch(render(makeRow(MemberToolRow, 'mcp__different-server__project_mailbox')), /data-member-tool="mailbox"/);
});

test('structured parts display content, shell fields and errors without routing keys, including continuation pages', async t => {
  const [{MemberToolRow}] = await loadGuiModules(t, [path + 'MemberToolRow.tsx']);
  const row = makeRow(MemberToolRow, 'write_file', {}, 'en-US');
  const part = (text, complete = true) => render(row.props.renderText(text, complete, 'output'));
  const args = JSON.stringify({params:{name:'private-driver',arguments:{path:'notes.json',content:'{"format":1}'}},id:'secret-request-id'});
  const body = part(args);
  assert.match(body, /notes\.json/);
  assert.match(body, /&quot;format&quot;:1/);
  assert.doesNotMatch(body, /private-driver|secret-request-id|arguments|params/);
  assert.doesNotMatch(part(args.slice(0, 35), false), /private-driver|params/);
  assert.match(part(args.slice(0, 35), false), /Load the next part/);
  const output = part(JSON.stringify({result:{content:[{type:'text',text:JSON.stringify({stdout:'same\nsame',stderr:'problem',exitCode:2,threadId:'hidden'})}]}}));
  assert.match(output, /same\nsame/);
  assert.match(output, /problem/);
  assert.match(output, /Exit code/);
  assert.doesNotMatch(output, /threadId|hidden/);
  const listing = part('{"entries":[{"kind":"file","name":"notes.json","id":"private-inode"}]}');
  assert.match(listing, /notes\.json/);
  assert.doesNotMatch(listing, /private-inode/);
  assert.match(part('{"entries":[{"kind":["file"],"name":"notes.json"}]}'), /No readable text/);
  assert.match(part('page one\n', false), /page one/);
  assert.match(part('{"_meta":{"traceId":"abc"}}'), /No readable text/);
});

test('legacy attempt reader keeps an official user-role prompt behind diagnostics and preserves Achbit human input', async t => {
  const [{AttemptActivityPages}] = await loadGuiModules(t, [path + 'AttemptActivity.tsx']);
  const message = (itemId, sequence, role, text, source) => ({...baseFact,itemId,sequence,kind:'message',role,text,source});
  const latest = {activity:[
    message('i1',1,'user','injected dispatch for an executor'),
    message('i2',2,'user','my actual question','achbit.userInput'),
    message('i3',3,'assistant','ready to deliver'),
  ],hostActivity:[message('opaque',4,'user','hidden when tool diagnostics are opened')]};
  const target = {projectId:'P',taskId:'T',attemptId:'A1'};
  const html = render(createElement(AttemptActivityPages,{latest,target,active:true,language:'en-US',status:'succeeded'}));
  assert.match(html, /data-member-diagnostic="executor-input"/);
  assert.match(html, /Diagnostics · Original executor input/);
  assert.doesNotMatch(html, /hidden when tool diagnostics are opened/);
  assert.doesNotMatch(html, /injected dispatch for an executor/);
  assert.match(html, /my actual question/);
  assert.match(html, /ready to deliver/);
});

test('the reading window counts a continuous segment once and preserves messages, task boundaries and attempts', async t => {
  const [{visibleFlow,groupMemberTools,memberFlow},{MemberToolGroup}] = await loadGuiModules(t,[path+'memberReadingFlow.ts',path+'MemberToolRow.tsx']);
  const a = {id:'a1',status:'running',registration:{kind:'dsh'}}, b={...a,id:'a2'};
  const task={id:'T',attempts:[a,b]}, other={...task,id:'T2'};
  const tool=(task,attempt,n,label='fs.read',more={})=>({kind:'tool',task,attempt,key:'call-'+n,
    fact:{...baseFact,itemId:'item-'+n,sequence:n,label,inputPreview:'file-'+n,state:'completed',...more}});
  const list=Array.from({length:80},(_,i)=>tool(task,a,i));
  const older={kind:'reply',task,attempt:a,key:'r',fact:{role:'user'}};
  const mail={kind:'mail',task,attempt:a,key:'letter',mail:{direction:'received',messageId:'mail-0'}};
  const title={kind:'assignment',key:'T2',task:other};
  const rows=[{kind:'attempt',key:'a1',attempt:a,task},older,...list,mail,
    tool(task,a,82,'bash',{commandPreview:'pwd',state:'failed'}),tool(task,a,83,'grep',{inputPreview:'needle'}),tool(task,b,84),title,tool(other,a,85)];
  const grouped=groupMemberTools(rows);
  assert.deepEqual(grouped.map(g=>g.kind==='tools'?g.items.length:g.kind),['attempt','reply',83,1,'assignment',1]);
  const window=visibleFlow(rows.slice(0,82),2,undefined,2);
  assert.deepEqual(window.rows.map(g=>g.kind),['attempt','reply','tools']);
  assert.equal(window.rows.at(-1).items.length,80);
  assert.equal(window.earlier,0);
  // Prepending or appending tool records in this segment retains its disclosure identity.
  const groupKey=grouped[2].key;
  for(const segment of [list.slice(20),[...list,tool(task,a,81)]])
    assert.equal(groupMemberTools([older,...segment]).at(-1).key,groupKey);
  const live = {...baseFact,itemId:'repeat',sequence:10,label:'read',inputPreview:'the-file',state:'running'};
  const settled = {...baseFact,itemId:'repeat',sequence:12,state:'completed'};
  const replay=memberFlow([{...task,attempts:[a]}],undefined,new Map([[a.id,{attempt:a,activity:[settled,live,settled,live]}]]));
  const replayGroup=groupMemberTools(replay).find(row=>row.kind==='tools');
  assert.equal(replayGroup.items.length,1);
  assert.equal(replayGroup.items[0].fact.inputPreview,'the-file');
  assert.equal(replayGroup.items[0].fact.state,'completed');
  const unkeyed={...live,itemId:undefined};
  const legacy=memberFlow([{...task,attempts:[a]}],undefined,new Map([[a.id,{attempt:a,activity:[unkeyed],
    hostActivity:[{...unkeyed,label:'evidence.read'}]}]]));
  const oldTools=legacy.filter(r=>r.kind==='tool');
  assert.equal(oldTools.length,2);
  assert.notEqual(oldTools[0].key,oldTools[1].key);
  const [group]=groupMemberTools(rows.slice(83,85));
  const props={...identity,row:group,active:true,onExpanded() {},language:'en-US'};
  const closed=render(createElement(MemberToolGroup,{...props,expanded:false}));
  assert.match(closed,/<details[^>]+data-member-tool-group[^>]*><summary/);
  assert.match(closed,/Run command, Search/);assert.doesNotMatch(closed,/other actions|1 command/);assert.match(closed,/data-status="failed"/);
  assert.doesNotMatch(closed,/data-tool-item|data-tool-part|needle|pwd/);
  const open=render(createElement(MemberToolGroup,{...props,expanded:true}));
  assert.match(open,/pwd/);assert.match(open,/needle/);assert.equal((open.match(/data-tool-item=/g)??[]).length,2);
  assert.doesNotMatch(open,/data-tool-part|data-tool-item="item-84"/);
});

test('DSH glob and MCP lists expose the recorded search, real resource names and explicit empty lists', async t => {
  const [{MemberToolRow}] = await loadGuiModules(t, [path + 'MemberToolRow.tsx']);
  const glob = makeRow(MemberToolRow,'glob',{inputPreview:'**/*.md'});
  assert.match(render(glob),/查找文件/);
  assert.match(render(glob),/\*\*\/\*\.md/);
  for (const [label, key, name, empty] of [
    ['list_mcp_resources','resources','列出 MCP 资源','没有可用的资源'],
    ['list_mcp_resource_templates','resourceTemplates','列出 MCP 资源模板','没有可用的资源模板'],
  ]) {
    const row=makeRow(MemberToolRow,label);
    assert.match(render(row),new RegExp(name));
    const output = (text, complete=true) => render(row.props.renderText(text,complete,'output'));
    assert.match(output('MCP server: achbit-member\n'+JSON.stringify({[key]:[]})),new RegExp(empty));
    const names=output(JSON.stringify({result:{[key]:[{name:'Project notes',uri:'local://notes',_meta:{traceId:'hidden'}}]}}));
    assert.match(names,/Project notes/);
    assert.doesNotMatch(names,/local:|traceId|hidden/);
    const partial=output('MCP server: achbit-member\n{"'+key+'":[',false);
    assert.match(partial,/加载下一段/);
    assert.doesNotMatch(partial,/没有可用/);
    assert.match(output('MCP server: achbit-member\nService unavailable'),/Service unavailable/);
    const input=render(row.props.renderText('{"server":"achbit-member","requestId":"hidden"}',true,'input'));
    assert.match(input,/achbit-member/);assert.doesNotMatch(input,/hidden/);
  }
});

test('a single tool opens directly and its detail stays expanded when another tool arrives', async t => {
  const [{MemberToolGroup}] = await loadGuiModules(t,[path+'MemberToolRow.tsx']);
  const item=(key,label,state) => ({kind:'tool',key,fact:{...baseFact,itemId:key,label,state},task:{id:'T'},attempt:{id:'A1'}});
  const shell=item('first','bash','failed');
  const mail=item('second','project_mailbox','completed');
  const openItems=new Set();let expanded=false;
  const props=items=>({...identity,row:{kind:'tools',key:'group',items},active:true,language:'en-US',openItems,expanded,
    onExpanded(open){expanded=open;},onItemExpanded(key,open){if(open)openItems.add(key);else openItems.delete(key);}});
  const single=MemberToolGroup(props([shell]));
  assert.match(render(single),/Run command/);assert.match(render(single),/data-status="failed"/);
  assert.doesNotMatch(render(single),/data-member-tool-group|data-tool-part=/);
  const mailbox=render(MemberToolGroup(props([mail])));
  assert.match(mailbox,/Use project mailbox/);assert.doesNotMatch(mailbox,/<details|<summary/);
  single.props.onDisclosureChange(true);
  const grown=render(MemberToolGroup(props([shell,mail])));
  assert.equal(expanded,true);assert.ok(openItems.has('first'));
  assert.match(grown,/data-member-tool-group[^>]*open=""/);
  assert.match(grown,/open="" data-tool-item="first"/);
  assert.match(grown,/data-tool-part="input"/);assert.match(grown,/data-tool-part="output"/);
  assert.doesNotMatch(grown,/data-tool-item="second" open=/);
});

test('member process keeps original letters with their attempt tools, then stops at every reading boundary', async t => {
  const [{memberFlow,groupMemberTools,visibleFlow,memberReadingScopes},{MemberToolGroup},{MemberMail}]=await loadGuiModules(t,[
    path+'memberReadingFlow.ts',path+'MemberToolRow.tsx',path+'MemberReadingRows.tsx']);
  const at=n=>new Date(Date.UTC(2026,11,6,0,0,n)).toISOString();
  const a={id:'A1',registration:{kind:'dsh'},status:'succeeded',result:'final',completedAt:at(15)};
  const b={...a,id:'A2',startedAt:at(16),completedAt:at(19)};
  const task={id:'T',title:'task',attempts:[a,b],createdAt:at(1)};
  const person={id:'M',name:'Robin'};
  const mail=(direction,id,sequence,text)=>({direction,type:'answer',messageId:id,sequence,createdAt:at(sequence),
    ...(direction==='received'?{receivedAt:at(sequence)}:{}),text,sender:person,recipients:[person]});
  const full='**Report**\n\n'+('猫 🐾 '.repeat(200))+'original ending';
  const first=mail('received','one',4,full),second=mail('sent','two',5,full);
  const tool=(sequence,id)=>({...baseFact,sequence,itemId:id,label:'bash',state:'failed',createdAt:at(sequence)});
  const speech=(sequence,text)=>({kind:'message',role:'assistant',sequence,itemId:'s'+sequence,text,state:'completed',createdAt:at(sequence)});
  const details=new Map([[a.id,{attempt:a,activity:[speech(2,'start'),tool(3,'shell'),speech(6,'progress'),tool(7,'finish')],
    communications:[first,first,second]}],[b.id,{attempt:b,activity:[tool(17,'shell')],communications:[]}]]);
  const raw=memberFlow([task],undefined,details);
  const group=groupMemberTools(raw);
  assert.deepEqual(group.map(r=>r.kind==='tools'?r.items.map(e=>e.kind==='mail'?e.mail.messageId:e.fact.itemId):r.kind),
    ['assignment','reply',['shell','one','two'],'reply',['finish'],'attempt',['shell'],'attempt']);
  const window=visibleFlow(raw,10);
  assert.equal(window.rows.length,group.length);
  assert.deepEqual(memberReadingScopes(group,'scope','native-member').map(s=>[s.sessionId,s.absoluteOnly]),[['scope',true]]);
  const [mixed]=group.filter(r=>r.kind==='tools');
  const props={...identity,row:mixed,active:true,language:'en-US',onExpanded(){}};
  const compact=render(createElement(MemberToolGroup,{...props,expanded:false}));
  assert.match(compact,/Run command, Receive messages, Send messages/);
  assert.match(compact,/data-status="failed"/);assert.doesNotMatch(compact,/original ending|Robin|data-tool-part/);
  const open=render(createElement(MemberToolGroup,{...props,expanded:true}));
  assert.match(open,/Reply received/);assert.match(open,/Reply sent/);assert.match(open,/Robin/);
  assert.doesNotMatch(open,/original ending/);
  const both=render(createElement(MemberToolGroup,{...props,expanded:true,openItems:new Set(mixed.items.map(row=>row.key))}));
  assert.equal((both.match(/original ending/g)??[]).length,2);assert.equal((both.match(/<strong>Report<\/strong>/g)??[]).length,2);
  assert.equal((both.match(/猫 🐾 /g)??[]).length,400);
  const [letter]=mixed.items.filter(r=>r.kind==='mail');
  const single=render(createElement(MemberToolGroup,{...props,row:{...mixed,items:[letter]},expanded:false}));
  assert.match(single,/data-member-message="mail"/);assert.doesNotMatch(single,/data-member-tool-group|original ending/);
  assert.match(render(createElement(MemberMail,{row:letter,language:'en-US',initiallyOpen:true})),/original ending/);
  const unknown={...first,messageId:'older',receivedAt:undefined};
  const legacy=memberFlow([task],undefined,new Map([[a.id,{attempt:a,communications:[unknown]}]]));
  assert.equal(legacy.find(r=>r.kind==='mail').at,undefined);
});

test('native mail shares a process only with tools from its assigned run and keeps its own workspace',async t=>{
  const [{memberFlow,groupMemberTools,memberReadingScopes}]=await loadGuiModules(t,[path+'memberReadingFlow.ts']);
  const at=n=>new Date(Date.UTC(2026,11,6,0,0,n)).toISOString();
  const attempt={id:'A',registration:{kind:'native'},sessionId:'S',runId:'R',status:'succeeded',completedAt:at(9)};
  const native={id:'T',title:'native',attempts:[attempt],createdAt:at(1)};
  const cliAttempt={id:'B',registration:{kind:'dsh'},sessionId:'vendor-id',status:'succeeded',completedAt:at(13)};
  const external={id:'V',title:'external',attempts:[cliAttempt],createdAt:at(12)};
  const tool=(runId,id,n)=>({activityId:id,sequence:n,kind:'tool',label:'fs.read',status:'completed',runId,callId:id,startedAt:at(n)});
  const session={sessionId:'S',activities:[tool('R','first',3),tool('R','second',5),tool('different-run','unassigned',10)],
    messages:[],narratives:[],plans:[],interactions:[],timeline:[{kind:'toolGroup',sequence:3,timelineId:'both',activityIds:['first','second']},
      {kind:'toolGroup',sequence:10,timelineId:'unassigned',activityIds:['unassigned']}]};
  const letter={direction:'received',type:'answer',messageId:'letter',sequence:4,createdAt:at(2),receivedAt:at(4),text:'exact text',
    sender:{id:'advisor',name:'Advisor'},recipients:[{id:'center',name:'Center'}]};
  const echo={sequence:3,itemId:'first',kind:'tool',label:'fs.read',state:'completed',createdAt:at(3)};
  const rows=groupMemberTools(memberFlow([native,external],session,new Map([['A',{attempt,activity:[echo],communications:[letter]}]])));
  const mixed=rows.find(r=>r.kind==='tools');
  assert.deepEqual(mixed.items.map(i=>i.kind==='mail'?i.mail.messageId:i.item.values[0].activityId),['first','letter','second']);
  assert.ok(rows.some(r=>r.kind==='session' && r.item.values[0].activityId==='unassigned'));
  assert.deepEqual(memberReadingScopes(rows,'S').map(s=>[s.sessionId,s.absoluteOnly]),[['S',false],['S',true]]);
});

test('member delivery keeps its anchor and body without an extra heading or wall-clock timestamp', async t => {
  const [{ReadingMessage}] = await loadGuiModules(t, [path+'MemberReadingRows.tsx']);
  const html = render(ReadingMessage({author:'assistant',name:'',text:'已完成验收',itemId:'final-1'}));
  assert.match(html,/data-conversation-anchor="final-1"/);
  assert.match(html,/已完成验收/);
  assert.doesNotMatch(html,/<header|<time|最终答复/);
});

test('tool groups summarize distinct actions and keep the individual edit and its failure', async t => {
  const [{MemberToolGroup}] = await loadGuiModules(t, [path+'MemberToolRow.tsx']);
  const operation = (key,label,state,extra) => ({kind:'tool',key,task:{id:'T'},attempt:{id:'A1'},
    fact:{...baseFact,itemId:key,label,state,...extra}});
  const row={kind:'tools',items:[
    operation('e1','apply_patch','completed',{inputPreview:'src/sidebar.ts'}),
    operation('e2','apply_patch','completed',{inputPreview:'src/reader.ts'}),
    operation('c1','bash','failed',{commandPreview:'node --test fixtures.mjs'}),
  ]};
  const props={...identity,row,active:true,language:'zh-CN',onExpanded(){}};
  const summary=render(createElement(MemberToolGroup,{...props,expanded:false}));
  assert.match(summary,/修改文件、运行命令/);
  assert.match(summary,/data-status="failed"/);
  assert.doesNotMatch(summary,/次文件|另 |sidebar\.ts|fixtures\.mjs/);
  const open=render(createElement(MemberToolGroup,{...props,expanded:true}));
  assert.match(open,/已编辑/);
  assert.match(open,/title="src\/sidebar\.ts">sidebar\.ts</);
  assert.match(open,/node --test fixtures\.mjs/);
  assert.equal((open.match(/data-tool-item=/g)??[]).length,3);
});

test('two official DSH turns keep one execution disclosure apiece, then the standalone final',async t=>{
  const [{memberFlow,visibleFlow,memberProcessFor},{LoopInput,TaskAnnouncement,AttemptMessage}]=await loadGuiModules(t,[
    path+'memberReadingFlow.ts',path+'MemberReadingRows.tsx']);
  const at=n=>new Date(Date.UTC(2026,11,7,0,0,n)).toISOString();
  const attempt={id:'A',registration:{kind:'dsh'},historySource:{kind:'official',driver:'dsh'},
    status:'succeeded',startedAt:at(1),completedAt:at(10),result:'先核验。正式交付一。'};
  const task={id:'T',title:'请验证。',inputOrigin:'user',attempts:[attempt],createdAt:at(0)};
  const fact=(sequence,kind,extra)=>({sequence,kind,createdAt:at(sequence),itemId:'id'+sequence,state:'completed',...extra});
  const events=[
    fact(1,'message',{role:'user',text:'PRIVATE ADAPTER PROMPT'}),
    fact(2,'message',{role:'assistant',text:'先核验。',vendorTurn:1}),
    fact(3,'tool',{label:'bash',vendorTurn:1}),fact(4,'message',{role:'assistant',text:'再核对。',vendorTurn:1}),
    fact(5,'message',{role:'assistant',phase:'final',text:'正式交付一。',vendorTurn:1}),
    fact(6,'message',{role:'user',phase:'turnStart',vendorTurn:2}),
    fact(7,'message',{role:'assistant',text:'阅读新来信。',vendorTurn:2}),fact(8,'tool',{label:'bash',vendorTurn:2}),
    fact(9,'message',{role:'assistant',phase:'final',text:'正式交付二。',vendorTurn:2}),
  ];
  const details=new Map([[attempt.id,{attempt,activity:events,nextBeforeActivitySequence:null}]]);
  const flow=memberFlow([task],null,details);
  const shown=visibleFlow(flow,20).rows;
  assert.deepEqual(shown.map(row=>row.kind),['assignment','reply','tools','reply','attempt','loopInput','reply','tools','reply']);
  assert.equal(shown[4].delivery.text,'正式交付一。');
  const process=memberProcessFor(shown,details,null);
  assert.deepEqual(shown.map(row=>process(row)?.id),[undefined,'["A",1]','["A",1]','["A",1]',undefined,undefined,'["A",2]','["A",2]',undefined]);
  const html=render(createElement(TaskAnnouncement,{task,language:'zh-CN'}));
  assert.match(html,/data-member-message="human"[^>]+data-input-origin="user"[^>]+local-agent__message--user/);
  const delegated=render(createElement(TaskAnnouncement,{task:{...task,inputOrigin:'agent'},language:'zh-CN'}));
  assert.match(delegated,/data-member-message="assignment" data-input-origin="agent".*委派/);
  assert.doesNotMatch(delegated,/data-member-message="human"/);
  const neutral=render(createElement(LoopInput,{row:shown[5],language:'zh-CN'}));
  assert.match(neutral,/后续输入/);
  assert.doesNotMatch(neutral,/PRIVATE|data-input-origin="user"/);
  assert.match(render(createElement(AttemptMessage,{row:shown[8],language:'zh-CN',active:true})),/正式交付二/);
});

test('a focused older attempt keeps one execution group within the noisy reply budget', async t => {
  const [{ visibleFlow, memberProcessFor }] = await loadGuiModules(t, [path + 'memberReadingFlow.ts']);
  const old = { id:'old', status:'succeeded', registration:{kind:'dsh'}, result:'old final' };
  const newer = { ...old, id:'new' };
  const task = { id:'T', attempts:[old,newer] };
  const vendorTool = { ...baseFact, vendorTurn:2 };
  const rows = [
    { kind:'assignment', key:'task', task },
    { kind:'tool', key:'target-tool', task, attempt:old, fact:vendorTool },
    { kind:'attempt', key:'old-final', task, attempt:old },
    ...Array.from({length:24},(_,i)=>({kind:'reply',key:'new-note:'+i,task,attempt:newer,
      fact:{kind:'message',role:'assistant',sequence:i+3,text:'Public note '+i}})),
    { kind:'attempt', key:'new-final', task, attempt:newer },
  ];
  assert.ok(!visibleFlow(rows,20).rows.some(row => row.kind==='tools'));
  const focused = visibleFlow(rows,20,old.id);
  const group = focused.rows.find(row => row.kind==='tools');
  assert.ok(group);
  assert.equal(group.items[0].key,'target-tool');
  assert.equal(focused.rows.filter(row => row.kind==='reply').length,19);
  assert.equal(focused.earlier,5);
  const process = memberProcessFor(focused.rows,new Map([[old.id,{attempt:old,activity:[
    {kind:'message',role:'assistant',phase:'final',vendorTurn:2,sequence:2},
  ]}]]),null);
  assert.equal(process(group)?.id,'["old",2]');
  assert.equal(process(focused.rows.find(row=>row.key==='old-final')),undefined);
});
