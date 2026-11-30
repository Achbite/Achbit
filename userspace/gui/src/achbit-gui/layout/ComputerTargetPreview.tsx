import { useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import type { ConversationReaderLayout } from '../../components/local-agent/LocalAgentPanel';
import type { UiLanguage } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { nativeBrowserCommand } from '../../services/nativeBrowser';
import { activateDesktopPreview, dismissPreview, isPreviewDismissed, restoreWindowPreview, type PreviewDismissals } from '../../services/computerPreview';
import { Button, UiIcon } from '../../ui-components';
import { useLiveWindowPreviews } from './useLiveWindowPreviews';
import { FloatingComputerPreview, type ShowWindowTarget } from './FloatingComputerPreview';
import { presentWindow, windowPreviewLabels, type WindowView } from './windowPreviewPresentation';
export { FloatingComputerPreview, ComputerPreviewTarget } from './FloatingComputerPreview';

const showWindowTarget: ShowWindowTarget = (target, sessionId, runId, signal) => 'previewId' in target
  ? nativeBrowserCommand(target, { action:'activateControlPreview', runId, previewId:target.previewId })
  : activateDesktopPreview(sessionId, runId, target, signal);

type PreviewProps = { readerLayout: ConversationReaderLayout; language: UiLanguage; hidden: boolean };
export function ComputerTargetPreview({ readerLayout, language, hidden }: PreviewProps) {
  const sessionId = useLocalAgentStore(s => s.sessionId);
  const run = useLocalAgentStore(s => s.projection?.sessionId === s.sessionId ? s.projection?.run : null);
  const runId = run && ['running','waiting'].includes(run.status) ? run.runId : null;
  const [dismissed,setDismissed] = useState<PreviewDismissals>({});
  return sessionId && runId ? <RunWindows key={JSON.stringify([sessionId,runId])}
    {...{ sessionId,runId,readerLayout,language,dismissed,hidden }} setHidden={(key,value) => setDismissed(s => value
      ? dismissPreview(s,sessionId,runId,key) : restoreWindowPreview(s,sessionId,runId,key))} /> : null;
}

function RunWindows({ sessionId,runId,readerLayout,language,dismissed,hidden,setHidden }: PreviewProps & {
  sessionId:string; runId:string; dismissed:PreviewDismissals; setHidden(key:string,value:boolean):void;
}) {
  const concealed = hidden || readerLayout.expanded, views = useLiveWindowPreviews(sessionId,runId,concealed);
  const label = windowPreviewLabels(language), cards = new Map<string,WindowView>([...views.desktop,...views.browser]);
  const slots = useRef(new Map<string,number>()), [order,setOrder] = useState<string[]>([]), overlay = useRef<HTMLDivElement>(null);
  const focusAfter = useRef<{key:string;restore:boolean}|null>(null);
  const pane = readerLayout.conversationBounds?.parentElement?.querySelector<HTMLElement>('.local-agent__viewport');
  const isHidden = (key:string) => isPreviewDismissed(dismissed,sessionId,runId,key);
  const hiddenCards = [...cards].filter(([key]) => isHidden(key));
  // Stable allocation: closing or restoring one window never repositions a sibling.
  if (!concealed) {
    for (const key of slots.current.keys()) if (!cards.has(key)) slots.current.delete(key);
    const used = new Set(slots.current.values());
    for (const key of cards.keys()) if (!slots.current.has(key)) {
      let i=0; while(used.has(i)) i++; used.add(i); slots.current.set(key,i);
    }
  }
  const raise = (key:string) => setOrder(list => list.at(-1)===key ? list : [...list.filter(v=>v!==key&&cards.has(v)),key]);
  const change = (key:string,next:boolean) => { focusAfter.current={key,restore:next}; setHidden(key,next); if(!next) raise(key); };
  useLayoutEffect(() => {
    const pending=focusAfter.current; if(!pending||concealed) return; focusAfter.current=null;
    const key=CSS.escape(pending.key), target=pending.restore ? pane?.querySelector<HTMLElement>(`[data-restore-window="${key}"]`)
      : overlay.current?.querySelector<HTMLElement>(`[data-window-key="${key}"] :is(.computer-target-preview__target,.computer-target-preview__fold,.computer-target-preview__close)`);
    if(document.activeElement===document.body||document.activeElement?.closest('[hidden]')) target?.focus({preventScroll:true});
  },[dismissed,pane,concealed]);
  const slotCount = Math.max(1, ...[...slots.current.values()].map(i => i + 1));
  return <><div ref={overlay} className="computer-target-preview" hidden={concealed||!cards.size} aria-label={label.title}>
    {[...cards].map(([key,view]) => <FloatingComputerPreview key={key} windowKey={key} view={view} sessionId={sessionId} runId={runId}
      language={language} readerLayout={readerLayout} concealed={concealed||isHidden(key)} index={slots.current.get(key)??0} count={slotCount} overlay={overlay}
      level={order.indexOf(key)+1} raised={order.at(-1)===key} onRaise={()=>raise(key)} onDismiss={()=>change(key,true)} onShowTarget={showWindowTarget} />)}
  </div>{pane&&!concealed&&hiddenCards.length>0&&createPortal(<div className="computer-preview-returns" aria-label={label.restore}><span>{label.restore}</span>
    {hiddenCards.map(([key,view])=>{const { title }=presentWindow(view,language); return <Button size="compact" key={key} data-restore-window={key}
      onClick={()=>change(key,false)} title={`${label.restore} · ${title}`}><UiIcon name="plus" size={12}/><span>{title}</span></Button>;})}
  </div>,pane)}</>;
}
