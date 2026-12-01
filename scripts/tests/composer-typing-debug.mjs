#!/usr/bin/env node
// node scripts/tests/composer-typing-debug.mjs --artifact bin/debug/win64 --work-root NEW_DIR
// Samples the packaged WebView without a remote debugger. Only a private copy of its Debug observer is instrumented.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { appendFile, cp, mkdir, readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { join, resolve } from 'node:path';
import { parseArgs, promisify } from 'node:util';

// Serialized into the test-only Debug observer, not shipped or installed. Use the browser's editor for
// selection/caret, soft wrapping and internal scrolling; don't implement typing by replacing its value.
function installProbe() {
  let receipt = {done:false};
  window.__ACHBIT_DEBUG_UI__.register('test.typing-viewport', {slot:null, pluginId:null, read:()=>receipt, actions:()=>({})});
  document.addEventListener('input', function start(event) {
    if (!event.target.matches('.local-agent__composer > textarea') || event.target.value !== 'start-probe') return;
    document.removeEventListener('input',start,true);
    const e=event.target, b=document.querySelector('.local-agent__body[aria-live="polite"]'), row=b.querySelector('article[data-message-id]');
    const frame=()=>new Promise(ok=>requestAnimationFrame(ok));
    const settle=async()=>{await frame();await frame();await frame();};
    const check=(ok,msg)=>{if(!ok)throw Error(msg);};
    const snapshot=()=>({top:b.scrollTop,gap:b.scrollHeight-b.clientHeight-b.scrollTop,line:row.getBoundingClientRect().bottom,
      editor:e.clientHeight,inputTop:e.getBoundingClientRect().top,inner:e.scrollTop,content:e.scrollHeight,following:b.hasAttribute('data-following-tail'),
      focused:e===document.activeElement,caret:e.selectionEnd,length:e.value.length});
    const type=text=>{check(document.execCommand('insertText',false,text),'Native editor declined insertion');};
    const cases=[];
    async function burst(label,following) {
      await settle(); const before=snapshot(), samples=[];
      for(const ch of '继续编辑而不换行再次输入正文') {type(ch); samples.push(snapshot()); await frame();samples.push(snapshot());await frame();}
      const peak=k=>Math.max(...samples.map(v=>Math.abs(v[k]-before[k])));
      cases.push({label,following,before,after:snapshot(),samples:samples.length,bodyMovement:peak('top'),lineMovement:peak('line'),editorMovement:peak('inputTop'),innerMovement:peak('inner'),
        peakGap:Math.max(...samples.map(v=>Math.abs(v.gap))),sameFocus:samples.every(v=>v.focused&&v.following===following&&v.caret===v.length)});
    }
    async function firstSoftWrap(start) {
      type('\n第二行\n第三行'); await settle();
      const before=snapshot(), samples=[before];
      check(before.editor===start.editor && before.inner===0,'Three lines should fit the initial editor');
      // Let WebView find the wrap point at its actual font, DPI and editor width.
      for(let i=0;i<256 && samples.at(-1).editor===before.editor;i++) {
        type('字'); samples.push(snapshot()); await frame(); samples.push(snapshot());
      }
      for(let i=0;i<4;i++) {await frame(); samples.push(snapshot());}
      const after=samples.at(-1);
      // Making room for one real row is correct; bouncing in the opposite direction isn't.
      const backtrack=(key,sign)=>{
        let peak=sign*before[key], reverse=0;
        for(const sample of samples) {const v=sign*sample[key]; peak=Math.max(peak,v); reverse=Math.max(reverse,peak-v);}
        return reverse;
      };
      return {before,after,typed:after.length-before.length,bodyBacktrack:backtrack('top',1),lineBacktrack:backtrack('line',-1),
        sameFocus:samples.every(v=>v.following && v.focused && v.caret===v.length)};
    }
    (async()=>{
      await settle(); await document.fonts.ready; e.focus({preventScroll:true});e.select();type('短草稿');await settle();const start=snapshot();
      check(start.top>350 && start.following && Math.abs(start.gap)<=2,'Expected following and scrollable transcript: '+JSON.stringify(start));
      const softWrap=await firstSoftWrap(start);e.select();type('短草稿');await settle();
      type('\n继续输入'.repeat(4));await settle();const growing=snapshot();check(growing.editor>start.editor,'Input did not grow');
      await burst('following-expanded',true);type('\n更多草稿'.repeat(20));await settle();
      // Put the full editor in its native inner-scroll position, rather than relying on
      // execCommand (which need not scroll a programmatically placed caret into view).
      e.scrollTop=e.scrollHeight;type('末');await settle();const capped=snapshot();
      check(capped.inner>0 && capped.content>capped.editor+30,'Input did not internally scroll: '+JSON.stringify(capped));
      await burst('following-internal-scroll',true);
      // Exercise the same outer gesture and native scroll owners without sending OS input to an unrelated window.
      b.dispatchEvent(new WheelEvent('wheel',{bubbles:true,deltaY:-450}));b.scrollBy(0,-450);await settle();
      check(!snapshot().following && snapshot().gap>150,'Reader did not detach');await burst('detached-internal-scroll',false);
      b.dispatchEvent(new WheelEvent('wheel',{bubbles:true,deltaY:8000}));b.scrollTop=b.scrollHeight;await settle();check(snapshot().following,'Follow did not resume');
      e.select();type('短草稿');await settle();const shrunk=snapshot();
      receipt={done:true,start,softWrap,growing,capped,shrunk,cases};
    })().catch(err=>{receipt={done:true,error:String(err),cases};});
  },true);
}

const {values}=parseArgs({options:{artifact:{type:'string'},'work-root':{type:'string'},'gui-assets':{type:'string'}}});
assert.equal(process.platform,'win32');
const artifact=resolve(values.artifact),root=resolve(values['work-root']);
const build=JSON.parse(await readFile(join(artifact,'BUILDINFO.json'),'utf8'));assert.ok(build.buildKind==='debug'&&build.debugControl);
await mkdir(root);const state=join(root,'state'),workspace=join(root,'workspace'),assets=join(root,'web');await mkdir(workspace);
await cp(values['gui-assets']?resolve(values['gui-assets']):join(artifact,'web-achbit-gui'),assets,{recursive:true});
assert.ok((await readFile(join(assets,'index.html'),'utf8')).includes('./debug/ui.js'));
await appendFile(join(assets,'debug/ui.js'),`\n;(${installProbe.toString()})();\n`);
const env={...process.env};for(const k of Object.keys(env))if(/^ACHBIT_|^(?:https?|all)_proxy$/i.test(k))delete env[k];
Object.assign(env,{ACHBIT_USER_ROOT:state,ACHBIT_RUNTIME_DIR:artifact,ACHBIT_CLIENT_DIST:assets,ACHBIT_LLM_API_KEY:'local-test',NO_PROXY:'127.0.0.1,localhost',WEBVIEW2_USER_DATA_FOLDER:join(root,'webview')});
const debug=async(words,params)=>JSON.parse((await promisify(execFile)(join(artifact,'achbit-cli.exe'),['debug',...words,'--state-root',state,...(params?['--params',JSON.stringify(params)]:[])],{env,cwd:artifact,windowsHide:true,timeout:90000,maxBuffer:8<<20})).stdout);
const action=(name,args={})=>debug(['action','--target','main','--name',name,'--observation','state'],{args});
const delta=(res,content,finish_reason=null)=>res.write(`data: ${JSON.stringify({choices:[{index:0,delta:{content},finish_reason}]})}\n\n`);
let stream,chunks=0,closed=false;
const server=createServer(async(req,res)=>{let raw='';for await(const c of req)raw+=c;const body=JSON.parse(raw);res.writeHead(200,{'content-type':'text/event-stream',connection:'close'});
  if(JSON.stringify(body.messages[0].content).includes('Name this conversation')){delta(res,'输入与跟随','stop');res.end('data: [DONE]\n\n');return;}
  stream=res;delta(res,'正在输出');const timer=setInterval(()=>{chunks++;delta(res,'·');},400);res.on('close',()=>{closed=true;clearInterval(timer);});});
await new Promise(ok=>server.listen(0,'127.0.0.1',ok));
const settings=join(state,'config/user/local/settings');await mkdir(settings,{recursive:true});
await writeFile(join(settings,'llm-profiles.json'),JSON.stringify({profiles:[{id:'typing',name:'Typing',model:'typing',kind:'openaiCompatible',providerFlavor:'openai',baseUrl:`http://127.0.0.1:${server.address().port}/v1`,contextWindowTokens:65536,maxOutputTokens:512,enabled:true}],defaultProfileId:'typing'}));
await writeFile(join(settings,'user-settings.json'),JSON.stringify({'workbench.language':'zh-CN','gui.autoUpdate':false}));
function component(value){if(!value||typeof value!=='object')return; if(value.id==='test.typing-viewport'&&'input' in value)return value.input;for(const v of Object.values(value)){const found=component(v);if(found)return found;}}
let launched=false;
try{
  await debug(['launch','--artifact',artifact,'--workspace',workspace]);launched=true;await action('window.focus');await action('ui.overlay',{enabled:false});
  const {sessionId}=await debug(['task','submit'],{profileId:'typing',text:Array.from({length:42},(_,i)=>`第 ${i+1} 段：用于检查阅读位置。`).join('\n\n')});
  await action('ui.action',{actionId:'navigation.sidebar.open-session',target:{sessionId}});
  await action('ui.action',{actionId:'composer.controls.input',text:'start-probe',waitFor:{componentId:'test.typing-viewport',path:['done'],equals:true,timeoutMs:15000}});
  const result=component(await debug(['surfaces','inspect','--target','main']));assert.ok(result?.done,'Private observer not loaded');
  await writeFile(join(root,'typing-receipt.json'),JSON.stringify({build,guiAssets:values['gui-assets']??'packaged',chunks,...result},null,2));
  for(const c of result.cases)console.log(c.label,JSON.stringify(c));assert.ok(!result.error,result.error);
  assert.ok(!closed && chunks>=2 && result.shrunk.editor===result.start.editor && result.shrunk.focused && Math.abs(result.shrunk.gap)<=2);
  const w=result.softWrap, growth=w.after.editor-w.before.editor;
  console.log('initial-soft-wrap',JSON.stringify(w));
  assert.ok(growth>0 && w.typed>0 && w.sameFocus && w.after.inner===0 && Math.abs(w.after.gap)<=2,'Expected a real soft wrap at the followed tail');
  assert.ok(Math.abs(w.after.top-w.before.top-growth)<=2 && Math.abs(w.before.line-w.after.line-growth)<=2 && w.bodyBacktrack<=2 && w.lineBacktrack<=2,
    'A soft wrap must move the transcript only by the space the new row needs');
  for(const c of result.cases)assert.ok(c.sameFocus&&c.editorMovement<=1&&c.innerMovement<=1&&c.lineMovement<=2&&c.bodyMovement<=2&&(!c.following||c.peakGap<=2),`Transcript jumped: ${c.label}`);
  console.log(`PASS Windows Debug: ${result.start.editor} → ${result.growing.editor} → ${result.capped.editor} px; typing, detached history, follow resumption and shrink.`);
}finally{if(stream&&!closed){delta(stream,'完成','stop');stream.end('data: [DONE]\n\n');}try{if(launched){await debug(['stop']);console.log('Owned Debug GUI and Host stopped.');}}finally{server.closeAllConnections();server.close();}}
