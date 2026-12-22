// Fixture-only Host transport. The production pollers, reconciliation, controls, and placement are mounted unchanged.
import { useLayoutEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { ComputerTargetPreview } from '../../src/achbit-gui/layout/ComputerTargetPreview';
import { useLocalAgentStore } from '../../src/state/localAgentStore';
import { installPaletteDefaults } from '../../src/theme/palette';
import { projectSession, emptySessionState } from '../../../session-core/src/local-agent/reducer';
import type { ConversationReaderLayout } from '../../src/components/local-agent/LocalAgentPanel';
import '../../src/achbit-gui/styles/achbitDesignTokens.css';
import '../../src/theme/paletteBase.css';
import '../../src/achbit-gui/achbitGui.css';
import '../../src/achbit-gui/styles/achbitShell.css';
import '../../src/achbit-gui/styles/achbitWorkbench.css';
import '../../src/components/local-agent/localAgentPanel.css';
installPaletteDefaults();
const sessionId='session:preview-windows', runId='run:windows';
const base=projectSession(emptySessionState(sessionId));
const projection={...base,run:{runId,status:'running'} as NonNullable<typeof base.run>};
useLocalAgentStore.setState({sessionId,projection,runtimeReady:true});
Object.defineProperty(navigator,'platform',{configurable:true,value:new URLSearchParams(location.search).get('platform') || 'MacIntel'});
const activations: string[]=[];
let showB=true,showPage=true,portrait=false,rejectOpen=false,versionA=1,versionB=1,reads=0;
let timeout=false, visibleActivationId:number|null=null;
let marker: {x:number;y:number;until:number} | undefined, holdNext=false, releaseHeld:(()=>void)|undefined;
const frame=(n:number,color:string,width=320,height=160,contrastPatch=false)=>({sequence:n,width,height,capturedAt:String(n),dataUrl:'data:image/svg+xml;charset=utf-8,'+encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"><rect width="320" height="160" fill="${color}"/>${contrastPatch?'<rect x="160" width="160" height="160" fill="#fafafa"/>':''}<text x="20" y="90" fill="white" font-size="36">${n}</text></svg>`)});
const nativeFetch=window.fetch;
window.fetch=async (input,init)=>{
  const url=String(input);if(!url.includes('/host/computer-preview'))return nativeFetch(input,init);
  const q=JSON.parse(String(init?.body));if(url.endsWith('/activate')){activations.push(`desk:${q.windowId}:${q.generation}`);return rejectOpen ? Response.json({ok:false,error:'window_generation_changed'},{status:409}) : Response.json({ok:true,data:{activated:true}});}
  reads++;
  const remainingMs=(marker?.until ?? 0)-Date.now();
  const windows=[...showB?[11,22]:[11]].map(id=>{const generation=id+100,n=id===11?versionA:versionB;return {state:'active',target:{windowId:id,generation,pid:7,app:'TextEdit',title:'同名手记',width:320,height:160},...(q.afterSequences?.[generation]===n?{}:{frame:frame(n,id===11?'#426452':'#805544',320,160,id===11)}),
    ...(id===11 && marker && remainingMs>0 ? {pointer:{x:marker.x,y:marker.y,coordinateSpace:'target-normalized',remainingMs}} : {})};});
  if(holdNext){holdNext=false;await new Promise<void>(done=>{releaseHeld=done;});releaseHeld=undefined;}
  return Response.json({ok:true,data:{windows}});
};
Object.assign(window,{__TAURI__:{core:{invoke:async (key:string,args?:{input:Record<string,unknown>})=>{
  if(key==='achbit_browser_host')return {hostInstanceId:'h',windowLabel:'main'};
  if(key==='achbit_browser_command'){
    if(args?.input.action==='activateControlPreview'){
      activations.push('browser:'+args.input.previewId);
      if (timeout) throw Error(`native_browser_page_not_visible: p; reason=surfaceNotMounted; session=${sessionId}; activationId=37`);
      return {activated:true};
    }
    return {windows:showPage?[{state:'active',target:{hostInstanceId:'h',windowLabel:'main',sessionId,previewId:'p',visibleActivationId,title:'展厅平面图',url:'https://gallery.test'},frame:portrait?frame(4,'#586773',390,930):frame(3,'#586773')}]:[],sampledPreviewId:'p'};
  }
  throw Error('Unexpected fixture command '+key);
}}},windowFixture:{activations,reads:()=>reads,timeout:()=>{timeout=true;},ack:(id:number)=>{visibleActivationId=id;timeout=false;},point:(x:number,y:number)=>{marker={x,y,until:Date.now()+900};},hold:()=>{holdNext=true;},release:()=>releaseHeld?.(),clearPoint:()=>{marker=undefined;},next:()=>{versionA+=2;versionB+=3;},closeB:()=>{showB=false;},page:(on:boolean)=>{showPage=on;},portrait:()=>{portrait=true;},reject:(on:boolean)=>{rejectOpen=on;},
 settle:()=>useLocalAgentStore.setState({projection:{...projection,run:{...projection.run,status:'releasing'}}})}});
function Fixture(){const [bounds,setBounds]=useState<HTMLDivElement|null>(null),[reader,setReader]=useState(false),[full,setFull]=useState(false),[settings,setSettings]=useState(false);
 const layout:ConversationReaderLayout={conversationBounds:bounds,visible:reader,expanded:full};
 useLayoutEffect(()=>{document.documentElement.style.setProperty('--ac-surface','#f7f8f5');},[]);
 return <main style={{height:'100dvh',display:'grid',gridTemplateRows:'44px minmax(0,1fr)'}}><nav><button id="reader" onClick={()=>setReader(v=>!v)}>Reader</button><button id="full" onClick={()=>setFull(v=>!v)}>Full</button><button id="settings" onClick={()=>setSettings(v=>!v)}>Settings</button></nav>
   <div className="achbit-gui-shell" style={{gridArea:'auto',gridTemplateColumns:reader?'minmax(0,1fr) 47%':'minmax(0,1fr) 290px'}}>
    <section className="local-agent" style={{gridColumn:1,gridRow:1,gridTemplateRows:'minmax(0,1fr) auto'}}>
      <div className="local-agent__viewport"><div className="local-agent__body">对照两个同名窗口与浏览器中的平面图。</div></div>
      <footer className="local-agent__composer-shell" style={{padding:12}}><textarea id="draft" aria-label="草稿"/></footer>
      <div ref={setBounds} style={{position:'absolute',inset:0,pointerEvents:'none'}}/>
    </section>
    {reader?<section id="actual-reader" style={{gridColumn:2,gridRow:1}}>Reader</section>:<aside className="achbit-gui-context-panel"><div style={{height:75}}>任务</div></aside>}
    <ComputerTargetPreview readerLayout={layout} hidden={settings} language="zh-CN"/>
   </div></main>;
}
createRoot(document.getElementById('root')!).render(<Fixture/>);
