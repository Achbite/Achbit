// Behavior contract: .task-artifacts/T-044-Floating_Motion-20261128/multi-window/live-contract.md
import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModule } from './gui-projection-contract.mjs';
const target=(id,generation)=>({windowId:id,pid:55,app:'One Editor',title:'Same name',generation,width:640,height:360});
const frame=(n)=>({sequence:n,capturedAt:String(n),width:640,height:360,dataUrl:'data:image/png;base64,'+n});
const active=(target,n)=>({state:'active',target,...(n?{frame:frame(n)}:{})});

test('a full native roster holds simultaneous live windows; deltas, replacement, closure and failures are per exact binding',async t=>{
 const {reconcilePreviewWindows,windowPreviewKey}=await loadGuiModule(t,'/src/services/computerPreview.ts');
 const a=target(21,101),b=target(22,102),key=x=>windowPreviewKey('desktop',x);
 let views=reconcilePreviewWindows('desktop',new Map(),{windows:[active(a,3),active(b,6)]});
 assert.equal(views.size,2);const oldB=views.get(key(b)).frame;
 views=reconcilePreviewWindows('desktop',views,{windows:[active(b),active(a,9)]});
 assert.equal(views.get(key(a)).frame.sequence,9);assert.equal(views.get(key(b)).frame,oldB);
 assert.equal(reconcilePreviewWindows('desktop',views,{pending:true}),views);
 views=reconcilePreviewWindows('desktop',views,{windows:[active({...a,generation:104}),active(b,12)]});
 assert.equal(views.get(key(a)).frame,undefined);assert.equal(views.get(key(b)).frame.sequence,12);
 views=reconcilePreviewWindows('desktop',views,{windows:[{state:'failed',target:a,reason:'A capture failed'},active(b,13)]});
 assert.equal(views.get(key(a)).reason,'A capture failed');assert.equal(views.get(key(b)).frame.sequence,13);
 views=reconcilePreviewWindows('desktop',views,{windows:[active(b)]});assert.equal(views.size,1);assert(!views.has(key(a)));
 assert.equal(reconcilePreviewWindows('desktop',views,{windows:[]}).size,0);
});
test('two browser pages with the identical URL have different presentation identities, safe through navigation',async t=>{
 const {windowPreviewKey}=await loadGuiModule(t,'/src/services/computerPreview.ts');
 const page={previewId:'a',url:'https://example.test/same',hostInstanceId:'host',windowLabel:'main',sessionId:'s'};
 assert.notEqual(windowPreviewKey('browser',page),windowPreviewKey('browser',{...page,previewId:'b'}));
 assert.equal(windowPreviewKey('browser',page),windowPreviewKey('browser',{...page,url:'about:blank'}));
});
