import { useLayoutEffect, useRef, useState, type RefObject } from 'react';
import type { ConversationReaderLayout } from '../../components/local-agent/LocalAgentPanel';
import type { UiLanguage } from '../../i18n';
import { previewActivationRecovered, targetIdentity, type PreviewWindowTarget } from '../../services/computerPreview';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { Button, CloseButton, ContextMenu, DisclosureSummary, IconButton, PanelHeader, UiIcon } from '../../ui-components';
import { returnFocusTo, useInteractionFocus } from '../../components/shared/interactionFocus';
import { presentWindow, windowPreviewLabels, type WindowView } from './windowPreviewPresentation';
import { useFloatingPreviewPosition } from './useFloatingPreviewPosition';
import { usePreviewMove, type PreviewPoint } from '../../components/shared/usePreviewMove';
import './computerTargetPreview.css';

export type ShowWindowTarget = (target:PreviewWindowTarget, sessionId:string, runId:string, signal:AbortSignal)=>Promise<unknown>;
interface Props {
  view:WindowView; sessionId:string|null; runId:string|null; language:UiLanguage; readerLayout:ConversationReaderLayout;
  concealed:boolean; index:number; count?:number; overlay:RefObject<HTMLDivElement|null>; raised:boolean; onRaise():void; onDismiss():void;
  onShowTarget:ShowWindowTarget; windowKey?:string; level?:number;
}
export function FloatingComputerPreview({view,sessionId,runId,language,readerLayout,concealed,index,count=1,overlay,raised,onRaise,onDismiss,onShowTarget,windowKey,level}:Props) {
  const identity=useUiOwner('workbench.controlPreview',undefined,{sessionId,runId,windowKey});
  const exact=targetIdentity(view.target), label=windowPreviewLabels(language);
  const [folded,setFold]=useState(false);
  const picture = Boolean(!folded && view.state === 'active' && view.frame && view.target);
  const aspect = picture && view.frame ? view.frame.width / view.frame.height : undefined;
  const [menu,setMenu]=useState<{x:number;y:number}|null>(null);
  const focusAfterFold=useRef(false);
  const fold=(value:boolean)=>{focusAfterFold.current=true;setMenu(null);setFold(value);};
  const details=useRef<HTMLDetailsElement>(null), summary=useRef<HTMLElement>(null);
  const [request,setRequest]=useState<{id:string;pending:boolean;error?:string}|null>(null), busy=useRef<AbortController|null>(null);
  useLayoutEffect(()=>{setRequest(null);setMenu(null);return()=>{busy.current?.abort();busy.current=null;};},[sessionId,runId,exact]);
  useLayoutEffect(()=>{if(concealed)setMenu(null);if((concealed||folded)&&details.current) details.current.open=false;},[concealed,folded]);
  const current=exact && request?.id===exact ? request : null;
  const {title,source,state,browser,issues}=presentWindow(view,language,current?.error,windowKey==='browser'?'browser':undefined);
  const issue=issues[0], mediaId=`${identity.instanceId}-picture`;
  const diagnostics = picture && !!issue;
  const {boundary,getPosition,onMove}=useFloatingPreviewPosition(readerLayout,index,count,aspect,concealed,overlay,diagnostics);
  const grip=usePreviewMove(getPosition,onMove), interaction=useInteractionFocus();
  useLayoutEffect(()=>{if(focusAfterFold.current){focusAfterFold.current=false;boundary.current?.querySelector<HTMLElement>('.computer-target-preview__target,.computer-target-preview__fold')?.focus({preventScroll:true});}},[folded,boundary]);
  const recovered = previewActivationRecovered(view.target, current?.error);
  useLayoutEffect(() => { if (recovered) setRequest(null); }, [recovered]);
  let subtitle = view.frame || !view.target || folded ? state : source;
  if (folded && issue) subtitle=issue.label;
  if (current?.pending) subtitle=label.opening;
  async function activate() {
    if(!view.target||!exact||!sessionId||!runId||view.state!=='active'||busy.current)return;
    const controller=new AbortController(); busy.current=controller; setRequest({id:exact,pending:true});
    try {
      await onShowTarget(view.target,sessionId,runId,controller.signal);
      if(!controller.signal.aborted)setRequest(null);
    } catch(error) {
      if(!controller.signal.aborted)setRequest({id:exact,pending:false,error:String(error)});
    } finally { if(busy.current===controller)busy.current=null; }
  }
  // The close button is a sibling of the live image, never inside its activation/drag target.
  const closeControl = <CloseButton {...identity.part('close')} size="compact" className="computer-target-preview__close" aria-label={`${label.close} · ${title}`}
    onPointerDown={e=>e.stopPropagation()} onClick={e=>{e.preventDefault();e.stopPropagation();onDismiss();}}/>;
  return <div {...identity.part('card')} ref={boundary} className="computer-target-preview__card" data-window-key={windowKey}
    data-raised={raised} data-folded={folded} data-picture={picture ? true : undefined} data-diagnostics={diagnostics || undefined} hidden={concealed} aria-label={`${source} · ${title}`} style={{zIndex:level??(raised?1:0)}}
    onPointerEnter={onRaise} onPointerDownCapture={onRaise} onFocusCapture={onRaise}
    onContextMenu={e=>{if(!picture||details.current?.contains(e.target as Node))return;e.preventDefault();onRaise();setMenu({x:e.clientX,y:e.clientY});}}
    onKeyDown={e=>{
      if(e.nativeEvent.isComposing||e.keyCode===229)return;
      if(picture && (e.key==='ContextMenu'||e.key==='F10'&&e.shiftKey)){e.preventDefault();const r=e.currentTarget.getBoundingClientRect();setMenu({x:r.left+8,y:r.bottom-8});return;}
      if(menu)return; // the menu owns its Escape and focus return
      if(e.key!=='Escape'||e.repeat||e.defaultPrevented)return;
      e.preventDefault();e.stopPropagation();
      if(details.current?.open){details.current.open=false;returnFocusTo(summary.current,interaction,details.current);return;}
      onDismiss();
    }}>
    {!picture && <PanelHeader className="computer-target-preview__bar">
      <div {...grip.handlers} {...identity.part('move')} className="computer-target-preview__grip">
        <UiIcon name={browser?'browser':'sidebar'} size={16}/><span><strong>{title}</strong>
          <small data-warning={!!issue||undefined}>{subtitle}</small></span>
      </div>
      {view.target && <IconButton size="compact" icon="chevronDown" className="computer-target-preview__fold" aria-controls={mediaId}
        aria-label={`${folded?label.expand:label.fold} · ${title}`} aria-expanded={!folded} onClick={()=>fold(!folded)}/>}
      {closeControl}
    </PanelHeader>}
    {view.target && <div id={mediaId} hidden={folded} className="computer-target-preview__media">
      {!folded && <ComputerPreviewTarget key={exact} identity={identity} view={view} language={language} activating={!!current?.pending}
        onActivate={()=>void activate()} getPosition={getPosition} onMove={onMove}/>}
      {picture && closeControl}
    </div>}
    {menu && picture && !concealed && <ContextMenu {...menu} label={title} anchor={boundary} className="achbit-gui-session-context-menu" onClose={reason=>{
      setMenu(null);if(reason==='escape')boundary.current?.querySelector<HTMLElement>('.computer-target-preview__target')?.focus({preventScroll:true});
    }}><Button size="compact" role="menuitem" onClick={()=>fold(true)}>{label.fold}</Button>
      <Button size="compact" role="menuitem" onClick={()=>{setMenu(null);onDismiss();}}>{label.close}</Button></ContextMenu>}
    {issue && <details key={JSON.stringify([exact,...issues.map(i=>i.lane)])} ref={details} className="computer-target-preview__details" hidden={!!view.target&&folded}>
      <DisclosureSummary ref={summary} title={label.details}><UiIcon name="info" size={13}/><span role="status">{issue.label}</span></DisclosureSummary>
      <div className="computer-target-preview__diagnostics" tabIndex={0} aria-label={label.details} data-selectable-text>
        {issues.map(i=><div key={i.lane}>{issues.length>1&&<strong>{i.label}</strong>}<pre>{i.detail}</pre></div>)}
      </div>
    </details>}
  </div>;
}

export function ComputerPreviewTarget({view,language,activating,onActivate,getPosition,onMove,identity}:{
  view:WindowView; language:UiLanguage; activating:boolean; onActivate():void; getPosition():PreviewPoint|null; onMove(p:PreviewPoint):void; identity?:ReturnType<typeof useUiOwner>;
}) {
  const label=windowPreviewLabels(language), {state,title}=presentWindow(view,language);
  const can=view.state==='active'&&!!view.target&&!activating, drag=usePreviewMove(getPosition,onMove), {frame,pointer}=view;
  return <Button {...identity?.part('target')} {...drag.handlers} className="computer-target-preview__target" aria-disabled={!can}
    aria-label={`${can?label.open:activating?label.opening:state} · ${title}`} onClick={event=>{
      const moved=drag.moved.current;drag.moved.current=false;
      if(event.button!==0 || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey || (moved && event.detail!==0)){event.preventDefault();return;}
      if(can)onActivate();
    }}>
    {frame ? <span className="computer-target-preview__image" style={{aspectRatio:`${frame.width} / ${frame.height}`}}>
      <img src={frame.dataUrl} alt={title} draggable={false}/>
      {pointer && pointer.expiresAt > Date.now() && <span className="computer-target-preview__pointer" aria-hidden="true"
        style={{left:`${pointer.x*100}%`,top:`${pointer.y*100}%`}}/>}
    </span> : <span className="computer-target-preview__placeholder"><UiIcon name={view.state==='accessibility'?'subagents':view.reason||view.frameError?'info':'network'} size={17}/>{state}</span>}
    <span className="computer-target-preview__open" aria-hidden="true"><UiIcon name={activating?'spinner':'showWindow'} size={15}/></span>
  </Button>;
}
