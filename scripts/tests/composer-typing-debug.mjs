#!/usr/bin/env node
// node scripts/tests/composer-typing-debug.mjs --artifact DEBUG_PACKAGE --work-root NEW_DIR [--stress]
// Samples the packaged WebView without a remote debugger. Only a private copy of its Debug observer is instrumented.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { existsSync } from 'node:fs';
import { appendFile, cp, mkdir, readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { join, resolve } from 'node:path';
import { parseArgs, promisify } from 'node:util';

// Serialized into the test-only Debug observer, not shipped or installed. Use the browser's editor for
// selection/caret, soft wrapping and internal scrolling; don't implement typing by replacing its value.
function installProbe(stress, mac) {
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
    const longDraft='开始\n'+('很长的一行🙂 mixed width 0123456789 '.repeat(4)+'\n').repeat(120)+'此处 TARGET 结尾';
    async function stressEdits(start) {
      const m={cycles:0,edits:0,stableFollow:0,stableDetached:0,bodyPeak:0,linePeak:0,detachedPeak:0,largeChars:longDraft.length,pasteCards:0};
      const parent=e.parentElement, initialRange=start.top+start.gap;
      let following=true, anchor=null;
      const observe=s=>{
        check(s.focused && s.following===following,'Lost the active editor or changed reader mode');
        if(anchor)m.detachedPeak=Math.max(m.detachedPeak,Math.abs(s.top-anchor.top),Math.abs(s.line-anchor.line));
      };
      function edit(command,text) {
        const before=snapshot();observe(before);
        check(document.execCommand(command,false,text),'Editor declined '+command);
        const after=snapshot();observe(after);m.edits++;
        // Measure within a single JS turn. Real rows added by streamed output, or by
        // growth of the editor, legitimately move the tail and are not a typing jump.
        if(before.editor===after.editor && before.gap+before.top===after.gap+after.top) {
          if(following)m.stableFollow++;else m.stableDetached++;
          m.bodyPeak=Math.max(m.bodyPeak,Math.abs(after.top-before.top));
          m.linePeak=Math.max(m.linePeak,Math.abs(after.line-before.line));
        }
      }
      const replace=text=>{e.select();edit('insertText',text);};
      async function pairs(count) {
        const draft=e.value, cursor=e.selectionEnd;
        for(let i=0;i<count;i++) { edit('insertText','中a7。'[i%4]);edit('delete');if(i%6===5){await frame();observe(snapshot());} }
        check(e.value===draft && e.selectionStart===cursor && e.selectionEnd===cursor,'Rapid edits changed draft or cursor');
      }
      async function atTail(){
        for(let i=0;i<16;i++){const s=snapshot();if(s.following && Math.abs(s.gap)<=2)return s;await frame();}
        throw Error('Following did not catch up to streamed rows');
      }
      for(let cycle=0;cycle<6;cycle++) {
        replace('一\n二\n三');await settle();check(snapshot().editor===start.editor,'Three lines should fit');
        for(let i=0;i<112;i++){edit('insertText','界');if(i%8===7)await frame();}
        await settle();check(e.clientHeight>start.editor,'Missing soft wrap');
        for(let i=0;i<14;i++)edit('insertText','\n行'+i);
        await settle();check(e.scrollHeight>e.clientHeight+30,'Missing internal scroll');e.scrollTop=e.scrollHeight;await pairs(72);
        const cap=e.clientHeight;replace(longDraft);await settle();await atTail();
        check(e.value===longDraft && e.clientHeight===cap && e.scrollHeight>cap*8,'Cap-to-cap replacement lost data or height');
        if (mac) {
          // WebKit groups consecutive scripted typing, including across setSelectionRange.
          // End the setup transaction in native history before assessing the next user edit.
          edit('undo');edit('redo');await settle();
          check(e.value===longDraft,'Preparing the undo boundary changed the long draft');
        }
        const pos=longDraft.lastIndexOf('TARGET'), changed=longDraft.replace('TARGET','替换');
        e.setSelectionRange(pos,pos+6);edit('insertText','替换');await settle();
        check(e.value===changed && e.selectionStart===pos+2 && e.selectionEnd===pos+2,'Selection replacement lost its cursor');
        edit('undo');await settle();check(e.value===longDraft,'Undo lost data');edit('redo');await settle();check(e.value===changed,'Redo lost data');
        // A real long paste is a different product path: exercise its paste handler, not the system clipboard.
        e.setSelectionRange(changed.length,changed.length);
        const clip=new DataTransfer();clip.setData('text/plain',longDraft);
        const paste=new ClipboardEvent('paste',{bubbles:true,cancelable:true,clipboardData:clip});e.dispatchEvent(paste);await settle();
        const card=parent.querySelector('.local-agent__pasted-text');check(paste.defaultPrevented && card && e.value===changed,'Long paste did not preserve draft and create a card');
        card.querySelector('.local-agent__paste-toggle').click();await settle();check(card.querySelector('textarea').value===longDraft,'Pasted card lost text');
        card.querySelector('.local-agent__pasted-text-header button').click();await settle();check(!card.isConnected && e.value===changed,'Removing card changed draft');m.pasteCards++;
        b.dispatchEvent(new WheelEvent('wheel',{bubbles:true,deltaY:-800}));b.scrollTop=Math.max(50,Math.min(480,b.scrollTop-500));await settle();
        anchor=snapshot();following=false;check(!anchor.following && anchor.gap>150,'Reader did not detach');
        replace('上翻阅读\n'+'段落\n'.repeat(28)+'末');await settle();e.scrollTop=e.scrollHeight;await pairs(48);
        replace('短');await settle();observe(snapshot());check(e.clientHeight===start.editor,'Detached editor did not shrink');
        replace('测'.repeat(150));await settle();const wide=e.clientWidth,h=e.clientHeight,oldWidth=parent.style.maxWidth;
        try {parent.style.maxWidth=Math.floor(parent.getBoundingClientRect().width*.52)+'px';await settle();observe(snapshot());
          check(e.clientWidth<wide-40 && e.clientHeight>h,'Narrow panel did not wrap');
        }finally{parent.style.maxWidth=oldWidth;}
        await settle();observe(snapshot());check(Math.abs(e.clientWidth-wide)<=1 && Math.abs(e.clientHeight-h)<=1,'Restoring width changed final editor size');
        anchor=null;following=true;b.dispatchEvent(new WheelEvent('wheel',{bubbles:true,deltaY:10000}));b.scrollTop=b.scrollHeight;await atTail();
        replace('短草稿');await settle();const end=await atTail();check(end.editor===start.editor && end.inner===0,'Short draft did not recover');m.cycles++;
      }
      const end=await atTail();m.streamGrowth=end.top+end.gap-initialRange;
      check(row.isConnected && e.isConnected && parent.querySelectorAll(':scope > textarea').length===1,'Measuring node leaked or editor was replaced');
      return m;
    }
    (async()=>{
      await settle(); await document.fonts.ready; e.focus({preventScroll:true});e.select();type('短草稿');await settle();const start=snapshot();
      check(start.top>350 && start.following && Math.abs(start.gap)<=2,'Expected following and scrollable transcript: '+JSON.stringify(start));
      if(stress){receipt={done:true,stress:await stressEdits(start),cases};return;}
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
      const beforeReplace=snapshot();e.select();type(longDraft);const afterReplace=snapshot();await settle();
      check(e.value===longDraft && afterReplace.editor===beforeReplace.editor && afterReplace.caret===longDraft.length,'Cap-to-cap replacement failed');
      const replacePeak=Math.max(Math.abs(afterReplace.top-beforeReplace.top),Math.abs(afterReplace.line-beforeReplace.line));
      e.select();type('短草稿');await settle();const shrunk=snapshot();
      receipt={done:true,start,softWrap,growing,capped,shrunk,replacePeak,cases};
    })().catch(err=>{receipt={done:true,error:String(err),cases};});
  },true);
}

const {values}=parseArgs({options:{artifact:{type:'string'},'work-root':{type:'string'},'gui-assets':{type:'string'},stress:{type:'boolean',default:false}}});
const mac = process.platform === 'darwin';
assert.ok(mac || process.platform === 'win32', 'Use the native macOS or Windows Debug package');
const artifact=resolve(values.artifact),root=resolve(values['work-root']);
const contents = join(artifact, 'Achbit-Debug.app', 'Contents');
const runtime = mac ? join(contents, 'Resources') : artifact;
const cli = mac ? join(contents, 'MacOS', 'achbit-cli') : join(artifact, 'achbit-cli.exe');
const build=JSON.parse(await readFile(join(runtime,'BUILDINFO.json'),'utf8'));assert.ok(build.buildKind==='debug'&&build.debugControl);
await mkdir(root);const state=join(root,'state'),workspace=join(root,'workspace'),assets=join(root,'web');await mkdir(workspace);
await cp(values['gui-assets']?resolve(values['gui-assets']):join(runtime,'web-achbit-gui'),assets,{recursive:true});
assert.ok((await readFile(join(assets,'index.html'),'utf8')).includes('./debug/ui.js'));
await appendFile(join(assets,'debug/ui.js'),`\n;(${installProbe.toString()})(${values.stress}, ${mac});\n`);
const env={...process.env};for(const k of Object.keys(env))if(/^ACHBIT_|^(?:https?|all)_proxy$/i.test(k))delete env[k];
Object.assign(env,{ACHBIT_USER_ROOT:state,ACHBIT_RUNTIME_DIR:runtime,ACHBIT_CLIENT_DIST:assets,ACHBIT_LLM_API_KEY:'local-test',NO_PROXY:'127.0.0.1,localhost'});
if (!mac) env.WEBVIEW2_USER_DATA_FOLDER = join(root, 'webview');
const debug=async(words,params)=>JSON.parse((await promisify(execFile)(cli,['debug',...words,'--state-root',state,...(params?['--params',JSON.stringify(params)]:[])],{env,cwd:artifact,windowsHide:true,timeout:90000,maxBuffer:8<<20})).stdout);
const action=(name,args={})=>debug(['action','--target','main','--name',name,'--observation','state'],{args});
const delta=(res,content,finish_reason=null)=>res.write(`data: ${JSON.stringify({choices:[{index:0,delta:{content},finish_reason}]})}\n\n`);
let stream,chunks=0,closed=false;
const server=createServer(async(req,res)=>{let raw='';for await(const c of req)raw+=c;const body=JSON.parse(raw);res.writeHead(200,{'content-type':'text/event-stream',connection:'close'});
  if(JSON.stringify(body.messages[0].content).includes('Name this conversation')){delta(res,'输入与跟随','stop');res.end('data: [DONE]\n\n');return;}
  stream=res;delta(res,'正在输出');const timer=setInterval(()=>{chunks++;delta(res,values.stress && chunks%4===0?`\n\n第 ${chunks/4} 行：正在持续增加正文高度。`:'·');},values.stress?45:400);res.on('close',()=>{closed=true;clearInterval(timer);});});
await new Promise(ok=>server.listen(0,'127.0.0.1',ok));
const settings=join(state,'config/user/local/settings');await mkdir(settings,{recursive:true});
await writeFile(join(settings,'llm-profiles.json'),JSON.stringify({profiles:[{id:'typing',name:'Typing',model:'typing',kind:'openaiCompatible',providerFlavor:'openai',baseUrl:`http://127.0.0.1:${server.address().port}/v1`,contextWindowTokens:65536,maxOutputTokens:values.stress?8192:512,enabled:true}],defaultProfileId:'typing'}));
await writeFile(join(settings,'user-settings.json'),JSON.stringify({'workbench.language':'zh-CN','gui.autoUpdate':false}));
function component(value){if(!value||typeof value!=='object')return; if(value.id==='test.typing-viewport'&&'input' in value)return value.input;for(const v of Object.values(value)){const found=component(v);if(found)return found;}}
let testError;
try{
  await debug(['launch','--artifact',artifact,'--workspace',workspace]);await action('window.focus');await action('ui.overlay',{enabled:false});
  const {sessionId}=await debug(['task','submit'],{profileId:'typing',text:Array.from({length:42},(_,i)=>`第 ${i+1} 段：用于检查阅读位置。`).join('\n\n')});
  await action('ui.action',{actionId:'navigation.sidebar.open-session',target:{sessionId}});
  await action('ui.action',{actionId:'composer.controls.input',text:'start-probe'});
  const deadline=Date.now()+(values.stress?90000:20000);let result;
  do {await new Promise(ok=>setTimeout(ok,400));result=component(await debug(['surfaces','inspect','--target','main']));} while(!result?.done && Date.now()<deadline);
  assert.ok(result?.done,'Private observer not loaded or timed out');
  await writeFile(join(root,'typing-receipt.json'),JSON.stringify({build,guiAssets:values['gui-assets']??'packaged',chunks,...result},null,2));
  for(const c of result.cases)console.log(c.label,JSON.stringify(c));assert.ok(!result.error,result.error);
  assert.ok(!closed && chunks>=2,'The reply must still be streaming');
  if (values.stress) {
    const m=result.stress;console.log('stress',JSON.stringify(m));
    assert.ok(m.cycles===6 && m.pasteCards===6 && m.edits>=2000 && m.stableFollow>=1000 && m.stableDetached>=350 && m.streamGrowth>60 && chunks>=30,'Insufficient pressure or no visible streamed growth');
    assert.ok(m.bodyPeak<=2 && m.linePeak<=2 && m.detachedPeak<=2,'Stress edits displaced the transcript');
  } else {
    assert.ok(result.replacePeak<=2,'Replacing one capped draft with another moved the transcript');
    assert.ok(result.shrunk.editor===result.start.editor && result.shrunk.focused && Math.abs(result.shrunk.gap)<=2);
    const w=result.softWrap, growth=w.after.editor-w.before.editor;
    console.log('initial-soft-wrap',JSON.stringify(w));
    assert.ok(growth>0 && w.typed>0 && w.sameFocus && w.after.inner===0 && Math.abs(w.after.gap)<=2,'Expected a real soft wrap at the followed tail');
    assert.ok(Math.abs(w.after.top-w.before.top-growth)<=2 && Math.abs(w.before.line-w.after.line-growth)<=2 && w.bodyBacktrack<=2 && w.lineBacktrack<=2,
      'A soft wrap must move the transcript only by the space the new row needs');
    for(const c of result.cases)assert.ok(c.sameFocus&&c.editorMovement<=1&&c.innerMovement<=1&&c.lineMovement<=2&&c.bodyMovement<=2&&(!c.following||c.peakGap<=2),`Transcript jumped: ${c.label}`);
    console.log(`PASS ${build.platform} Debug: ${result.start.editor} → ${result.growing.editor} → ${result.capped.editor} px; typing, detached history, follow resumption and shrink.`);
  }
} catch (error) {
  testError = error;
  throw error;
} finally {
  try {
    if (stream && !closed) { delta(stream,'完成','stop'); stream.end('data: [DONE]\n\n'); }
    // launch can publish an owned Host before discovering that its GUI cannot start.
    const controller = join(state, 'data/agent-runtime/debug-controller.json');
    if (existsSync(controller) && JSON.parse(await readFile(controller, 'utf8')).ownsHost === true) {
      await debug(['stop']);
      console.log('Owned Debug processes stopped.');
    }
  } catch (cleanupError) {
    if (!testError) throw cleanupError;
    throw new AggregateError([testError, cleanupError], 'Debug test and cleanup both failed', {cause:testError});
  } finally {
    server.closeAllConnections();
    server.close();
  }
}
