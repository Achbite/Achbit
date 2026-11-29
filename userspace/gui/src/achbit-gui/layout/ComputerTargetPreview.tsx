import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type RefObject, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import type { ConversationReaderLayout } from '../../components/local-agent/LocalAgentPanel';
import type { UiLanguage } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { nativeBrowserCommand } from '../../services/nativeBrowser';
import { activateDesktopPreview, constrainPreviewPosition, dismissPreview, isPreviewDismissed, restoreWindowPreview, targetIdentity,
  previewPlacement, previewRailElements, type PreviewDismissals, type ComputerPreview, type PreviewWindowTarget } from '../../services/computerPreview';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { Button, CloseButton, IconButton, UiIcon } from '../../ui-components';
import { useLiveWindowPreviews } from './useLiveWindowPreviews';
import './computerTargetPreview.css';

const copy = {
  'zh-CN': { close:'隐藏此浮窗', title:'操作预览', open:'显示目标', move:'拖动或用方向键移动；Shift 加速', active:'实时画面', noFrame:'等待画面', accessibility:'仅辅助功能 · 未采集画面', starting:'正在连接', updating:'正在更新', stopping:'正在结束', stopped:'已结束', inactive:'目标未连接', closed:'目标已关闭', failed:'预览失败', browser:'浏览器', desktop:'桌面窗口', expand:'展开预览', fold:'折叠预览', restore:'恢复预览' },
  'en-US': { close:'Hide this preview', title:'Operation previews', open:'Show target', move:'Drag or use arrow keys; hold Shift for larger steps', active:'Live frame', noFrame:'Waiting for a frame', accessibility:'Accessibility only · no screen capture', starting:'Connecting', updating:'Updating', stopping:'Finishing', stopped:'Finished', inactive:'Target disconnected', closed:'Target closed', failed:'Preview failed', browser:'Browser', desktop:'Desktop window', expand:'Expand preview', fold:'Collapse preview', restore:'Restore preview' },
};
type Labels=typeof copy['en-US'];type View=ComputerPreview<PreviewWindowTarget>;type Point={left:number;top:number};
const labels=(language:UiLanguage)=>copy[language==='zh-CN'?'zh-CN':'en-US'];
function describe(view:View,l:Labels){const t=view.target;return { title:t?('url'in t?t.title||t.url:t.title||t.app):l.title,
  source:t&&'url'in t?l.browser:l.desktop, state:view.frameError?l.failed:view.state==='active'&&!view.frame?l.noFrame:l[view.state as keyof Labels]??view.state };}

export function ComputerTargetPreview({ readerLayout, language, hidden }: { readerLayout:ConversationReaderLayout;language:UiLanguage;hidden:boolean }) {
  const sessionId=useLocalAgentStore(s=>s.sessionId);
  const run=useLocalAgentStore(s=>s.projection?.sessionId===s.sessionId?s.projection?.run:null);
  const runId=run&&['running','waiting'].includes(run.status)?run.runId:null;
  const [dismissed,setDismissed]=useState<PreviewDismissals>({});
  return sessionId&&runId?<RunWindows key={JSON.stringify([sessionId,runId])} {...{sessionId,runId,readerLayout,language,dismissed,hidden}}
    setHidden={(key,value)=>setDismissed(s=>value?dismissPreview(s,sessionId,runId,key):restoreWindowPreview(s,sessionId,runId,key))}/>:null;
}
function RunWindows({sessionId,runId,readerLayout,language,dismissed,hidden,setHidden}:{sessionId:string;runId:string;readerLayout:ConversationReaderLayout;language:UiLanguage;dismissed:PreviewDismissals;hidden:boolean;setHidden(key:string,value:boolean):void}){
  const concealed=hidden||readerLayout.expanded, views=useLiveWindowPreviews(sessionId,runId,concealed), label=labels(language);
  const cards=new Map<string,View>([...views.desktop,...views.browser]);
  const slots=useRef(new Map<string,number>()),[order,setOrder]=useState<string[]>([]), overlay=useRef<HTMLDivElement>(null);
  const focusAfter=useRef<{key:string;restore:boolean}|null>(null);
  const pane=readerLayout.conversationBounds?.parentElement?.querySelector<HTMLElement>('.local-agent__viewport');
  const isHidden=(key:string)=>isPreviewDismissed(dismissed,sessionId,runId,key);
  const hiddenCards=[...cards].filter(([key])=>isHidden(key));
  // Keep slots when a sibling disappears so closing it cannot move a different window.
  if(!concealed){ for(const key of slots.current.keys())if(!cards.has(key))slots.current.delete(key);
    const used=new Set(slots.current.values());for(const key of cards.keys())if(!slots.current.has(key)){let i=0;while(used.has(i))i++;used.add(i);slots.current.set(key,i);} }
  const raise=(key:string)=>setOrder(list=>list.at(-1)===key?list:[...list.filter(v=>v!==key&&cards.has(v)),key]);
  const change=(key:string,next:boolean)=>{focusAfter.current={key,restore:next};setHidden(key,next);if(!next)raise(key);};
  useLayoutEffect(()=>{const pending=focusAfter.current;if(!pending||concealed)return;focusAfter.current=null;
    const key=CSS.escape(pending.key),target=pending.restore?pane?.querySelector<HTMLElement>(`[data-restore-window="${key}"]`):overlay.current?.querySelector<HTMLElement>(`[data-window-key="${key}"] .computer-target-preview__grip`);
    if(document.activeElement===document.body||document.activeElement?.closest('[hidden]'))target?.focus({preventScroll:true});
  },[dismissed,pane,concealed]);
  return <><div ref={overlay} className="computer-target-preview" hidden={concealed||!cards.size} aria-label={label.title}>
    {[...cards].map(([key,view])=><FloatingComputerPreview key={key} windowKey={key} view={view} sessionId={sessionId} runId={runId} language={language}
      readerLayout={readerLayout} concealed={concealed||isHidden(key)} index={slots.current.get(key)??0} overlay={overlay}
      level={order.indexOf(key)+1} raised={order.at(-1)===key} onRaise={()=>raise(key)} onDismiss={()=>change(key,true)} />)}
    </div>{pane&&!concealed&&hiddenCards.length>0&&createPortal(<div className="computer-preview-returns" aria-label={label.restore}><span>{label.restore}</span>
      {hiddenCards.map(([key,view])=><Button size="compact" key={key} data-restore-window={key} onClick={()=>change(key,false)} title={`${label.restore} · ${describe(view,label).title}`}>
        <UiIcon name="plus" size={12}/><span>{describe(view,label).title}</span></Button>)}</div>,pane)}</>;
}

function usePreviewMove(getPosition:()=>Point|null,onMove:(p:Point)=>void){
  const drag=useRef<{ id:number;x:number;y:number;left:number;top:number;handle:HTMLButtonElement }|null>(null), moved=useRef(false);
  useEffect(()=>()=>{const a=drag.current;drag.current=null;if(a?.handle.hasPointerCapture(a.id))a.handle.releasePointerCapture(a.id);},[]);
  function end(e:ReactPointerEvent<HTMLButtonElement>,cancel=false){if(drag.current?.id!==e.pointerId)return;drag.current=null;if(cancel)moved.current=true;delete e.currentTarget.dataset.dragging;if(e.currentTarget.hasPointerCapture(e.pointerId))e.currentTarget.releasePointerCapture(e.pointerId);}
  return { moved, handlers:{onPointerDown:(e:ReactPointerEvent<HTMLButtonElement>)=>{if(e.button!==0||!e.isPrimary)return;moved.current=false;const p=getPosition();if(!p)return;drag.current={id:e.pointerId,x:e.clientX,y:e.clientY,left:p.left,top:p.top,handle:e.currentTarget};e.currentTarget.setPointerCapture(e.pointerId);},
    onPointerMove:(e:ReactPointerEvent<HTMLButtonElement>)=>{const a=drag.current;if(!a||a.id!==e.pointerId)return;const dx=e.clientX-a.x,dy=e.clientY-a.y;if(!moved.current&&Math.hypot(dx,dy)<4)return;moved.current=true;e.preventDefault();e.currentTarget.dataset.dragging='true';onMove({left:a.left+dx,top:a.top+dy});},onPointerUp:(e:ReactPointerEvent<HTMLButtonElement>)=>end(e),onPointerCancel:(e:ReactPointerEvent<HTMLButtonElement>)=>end(e,true),onLostPointerCapture:(e:ReactPointerEvent<HTMLButtonElement>)=>end(e,true),
    onKeyDown:(e:KeyboardEvent<HTMLButtonElement>)=>{if(e.nativeEvent?.isComposing||e.keyCode===229||e.altKey||e.ctrlKey||e.metaKey)return;const p=getPosition(),v=({ArrowLeft:[-1,0],ArrowRight:[1,0],ArrowUp:[0,-1],ArrowDown:[0,1]} as Record<string,number[]>)[e.key];if(!v||!p)return;e.preventDefault();const n=e.shiftKey?40:10;onMove({left:p.left+v[0]*n,top:p.top+v[1]*n});}}};
}

/** Each window owns its coordinates, disclosure, target activation and original error. */
export function FloatingComputerPreview({view,sessionId,runId,language,readerLayout,concealed,index,overlay,raised,onRaise,onDismiss,windowKey,level}: {
  view:View;sessionId:string|null;runId:string|null;language:UiLanguage;readerLayout:ConversationReaderLayout;concealed:boolean;index:number;overlay:RefObject<HTMLDivElement|null>;
  raised:boolean;onRaise():void;onDismiss():void;windowKey?:string;level?:number;
}){
  const identity=useUiOwner('workbench.controlPreview',undefined,{sessionId,runId,windowKey});
  const label=labels(language),{title,source,state}=describe(view,label), exact=targetIdentity(view.target);
  const boundary=useRef<HTMLDivElement>(null),manual=useRef<Point|null>(null),alignRef=useRef<(()=>void)|null>(null);
  const [fold,setFold]=useState<boolean|null>(null),[narrow,setNarrow]=useState(false),folded=fold??narrow;
  const [request,setRequest]=useState<{id:string;pending:boolean;error?:string}|null>(null),busy=useRef<AbortController|null>(null);
  useLayoutEffect(()=>{setRequest(null);return()=>{busy.current?.abort();busy.current=null;};},[sessionId,runId,exact]);
  const getPosition=()=>boundary.current?.getBoundingClientRect()??null;
  const onMove=(p:Point)=>{manual.current=p;alignRef.current?.();};
  const grip=usePreviewMove(getPosition,onMove);
  useLayoutEffect(()=>{
    const el=boundary.current,layer=overlay.current,shell=layer?.parentElement;
    const pane=readerLayout.conversationBounds??shell?.querySelector<HTMLElement>('.achbit-gui-session-main');
    if(concealed||!el||!layer||!shell||!pane)return;
    const panel=pane.closest('.local-agent')??pane,composer=panel.querySelector<HTMLElement>('.local-agent__composer-shell');
    const rail=readerLayout.visible?null:shell.querySelector<HTMLElement>('.achbit-gui-context-panel');
    let content:Element[]=[];
    const align=()=>{
      const page=shell.getBoundingClientRect(),p=pane.getBoundingClientRect(),screen={width:innerWidth,height:innerHeight},r=rail?.getBoundingClientRect();
      const restore=panel.querySelector('.computer-preview-returns')?.getBoundingClientRect();
      const top=Math.max(p.top,restore?.bottom??0),bounds={left:p.left,right:p.right,top,bottom:p.bottom,width:p.width,height:p.bottom-top};
      const inputTop=composer?.getBoundingClientRect().top??p.bottom;
      const tail=Math.max(r?.top??0,...content.map(c=>c.getBoundingClientRect().bottom));
      const railSpace=r&&r.width>0?previewPlacement(bounds,r,tail,screen,screen.height):null;
      const railRows=railSpace&&railSpace.width>=180?Math.floor(railSpace.maxHeight/192):0;
      const inRail=index<railRows&&!!railSpace,area=inRail?railSpace!:previewPlacement(bounds,null,0,screen,inputTop);
      const compact=!inRail&&(p.width<500||area.maxHeight<184||!!composer?.classList.contains('local-agent__composer-shell--decision'));
      setNarrow(old=>old===compact?old:compact);
      const w=area.width,slot=Math.max(0,index-railRows),cols=Math.max(1,Math.floor((p.width-12)/(w+10))),rowHeight=compact?66:194;
      const rows=Math.max(1,Math.floor(area.maxHeight/rowHeight));
      const home=inRail?{left:area.left,top:area.top+index*192}:{left:area.left-(slot%cols)*(w+10),top:area.top+(Math.floor(slot/cols)%rows)*rowHeight+(Math.floor(slot/(rows*cols))%4)*14};
      const want=manual.current??home;
      const onRail=r&&r.width&&(!manual.current?inRail:want.left+w>r.left&&railSpace&&railSpace.maxHeight>=88);
      // A manual card may straddle rail and conversation below the rail facts. It still ends above the input whenever it overlaps that column.
      const freeCrossing=!!manual.current&&onRail&&want.top>=tail+12&&want.left<r!.left;
      const safe=freeCrossing?{left:bounds.left,right:r!.right,top:Math.max(bounds.top,tail),bottom:Math.min(bounds.bottom,r!.bottom),width:r!.right-bounds.left,height:bounds.height}
        :onRail?{left:r!.left,top:tail,right:r!.right,bottom:r!.bottom,width:r!.width,height:r!.bottom-tail}:bounds;
      const bottom=onRail&&!freeCrossing?screen.height:inputTop;
      const limit=constrainPreviewPosition(want,{width:w,height:0},safe,screen,bottom);
      Object.assign(el.style,{width:`${limit.width}px`,maxHeight:`${limit.maxHeight}px`,visibility:limit.maxHeight<24?'hidden':''});
      const fit=constrainPreviewPosition(want,{width:limit.width,height:el.offsetHeight},safe,screen,bottom);
      el.style.left=`${fit.left-page.left}px`;el.style.top=`${fit.top-page.top}px`;
    };
    const observer=new ResizeObserver(align);for(const n of [shell,pane,composer,rail,el,panel.querySelector('.local-agent__viewport')])if(n)observer.observe(n);
    const refresh=()=>{const next=rail?previewRailElements(rail):[];for(const n of content)if(!next.includes(n))observer.unobserve(n);for(const n of next)if(!content.includes(n))observer.observe(n);content=next;align();};
    refresh();alignRef.current=align;const mutation=new MutationObserver(refresh);
    if(rail)mutation.observe(rail,{subtree:true,childList:true,attributes:true,attributeFilter:['class','style','hidden']});
    if(composer)mutation.observe(composer,{attributes:true,attributeFilter:['class']});
    const viewport=panel.querySelector('.local-agent__viewport');if(viewport)mutation.observe(viewport,{childList:true});
    rail?.addEventListener('scroll',align);window.addEventListener('resize',align);
    return()=>{alignRef.current=null;observer.disconnect();mutation.disconnect();rail?.removeEventListener('scroll',align);window.removeEventListener('resize',align);};
  },[readerLayout.visible,readerLayout.expanded,readerLayout.conversationBounds,index,concealed,overlay]);
  async function activate(){const target=view.target;if(!target||!exact||!sessionId||!runId||view.state!=='active'||busy.current)return;
    const req=new AbortController();busy.current=req;setRequest({id:exact,pending:true});try{
      if('previewId'in target)await nativeBrowserCommand(target,{action:'activateControlPreview',runId,previewId:target.previewId});
      else await activateDesktopPreview(sessionId,runId,target,req.signal);
      if(!req.signal.aborted)setRequest(null);
    }catch(error){if(!req.signal.aborted)setRequest({id:exact,pending:false,error:String(error)});}finally{if(busy.current===req)busy.current=null;}
  }
  return <div {...identity.part('card')} ref={boundary} className="computer-target-preview__card" data-window-key={windowKey} data-raised={raised} data-folded={folded} hidden={concealed}
    aria-label={`${source} · ${title}`} style={{zIndex:level??(raised?1:0)}} onPointerDownCapture={onRaise} onFocusCapture={onRaise} onKeyDown={e=>{
      if(e.key!=='Escape'||e.nativeEvent.isComposing||e.keyCode===229||e.repeat||e.defaultPrevented)return;e.preventDefault();e.stopPropagation();onDismiss();}}>
    {view.target&&<div className="computer-target-preview__bar"><Button {...grip.handlers} {...identity.part('move')} className="computer-target-preview__grip" size="compact" title={`${source} · ${title} · ${label.move}`} aria-label={`${label.move} · ${title}`}>
      <UiIcon name={'previewId'in view.target?'browser':'terminal'} size={16}/><span><strong>{title}</strong><small>{source} {index+1} · {state}</small></span></Button>
      <IconButton size="compact" icon={folded?'chevronDown':'minus'} aria-label={`${folded?label.expand:label.fold} · ${title}`} aria-expanded={!folded} onClick={()=>setFold(!folded)}/></div>}
    {(!folded||!view.target)&&<ComputerPreviewTarget key={exact} identity={identity} view={view} language={language} activating={!!exact&&request?.id===exact&&request.pending} onActivate={()=>void activate()} getPosition={getPosition} onMove={onMove}/>}
    <CloseButton {...identity.part('close')} size="compact" className="computer-target-preview__close" aria-label={`${label.close} · ${title}`} onPointerDown={e=>e.stopPropagation()} onClick={e=>{e.preventDefault();e.stopPropagation();onDismiss();}}/>
    {(view.frameError||view.reason)&&<p className="computer-target-preview__error" role="status">{view.frameError||view.reason}</p>}
    {request?.id===exact&&request?.error&&<p className="computer-target-preview__error" role="alert">{request.error}</p>}
  </div>;
}

export function ComputerPreviewTarget({view,language,activating,onActivate,getPosition,onMove,identity}:{view:View;language:UiLanguage;activating:boolean;onActivate():void;getPosition():Point|null;onMove(p:Point):void;identity?:ReturnType<typeof useUiOwner>}){
  const l=labels(language),{state,title}=describe(view,l),can=view.state==='active'&&!!view.target&&!activating,drag=usePreviewMove(getPosition,onMove),{frame,pointer}=view;
  return <button {...identity?.part('target')} {...drag.handlers} type="button" className="computer-target-preview__target" aria-disabled={!can} aria-label={`${can?l.open:state} · ${title} · ${l.move}`} title={`${can?l.open:state} · ${l.move}`}
    onClick={e=>{const moved=drag.moved.current;drag.moved.current=false;if(moved&&e.detail!==0){e.preventDefault();e.stopPropagation();return;}if(can)onActivate();}}>
    {frame?<span className="computer-target-preview__image" style={{aspectRatio:`${frame.width} / ${frame.height}`,width:`min(100%, calc(154px * ${frame.width/frame.height}))`}}><img src={frame.dataUrl} alt={title} draggable={false}/>
      {pointer&&Number.isFinite(pointer.x)&&Number.isFinite(pointer.y)&&<span className={`computer-target-preview__pointer${pointer.pulse?' computer-target-preview__pointer--pulse':''}`} style={{left:`${Math.max(0,Math.min(1,pointer.x))*100}%`,top:`${Math.max(0,Math.min(1,pointer.y))*100}%`}}/>}</span>:<span className="computer-target-preview__placeholder"><UiIcon name={view.state==='accessibility'?'subagents':view.reason||view.frameError?'info':'network'} size={17}/>{state}</span>}
  </button>;
}
