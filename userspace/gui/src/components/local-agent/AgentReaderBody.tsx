import { useLayoutEffect, useRef, type ReactNode } from 'react';
import type { UiLanguage } from '../../i18n';
import { JumpToLatest } from './JumpToLatest';
import { useReadingViewport } from './useConversationViewport';

/** Member readers start at the latest entry. An explicitly addressed decision or receipt owns its initial position. */
export function AgentReaderBody({ viewKey, active, ready, addressed, language, className = '', children }: {
  viewKey: string; active: boolean; ready: boolean; addressed: boolean; language: UiLanguage;
  className?: string; children: ReactNode;
}) {
  const viewport = useReadingViewport({ sessionId: active ? viewKey : null, loading: !ready, surface: active && ready,
    initialPosition: addressed ? 'addressed' : 'latest' });
  const { bodyRef, transcriptRef } = viewport;
  const disclosureNumber = useRef(0);
  useLayoutEffect(() => {
    if (active && ready && !addressed) bodyRef.current?.focus({ preventScroll: true });
  }, [active, ready, addressed, viewKey, bodyRef]);
  return <>
    <div ref={bodyRef} {...viewport.bodyHandlers} data-viewer-focus="" className={`agent-tasks__child-body ${className}`} onClickCapture={event => {
      const control = (event.target as Element).closest<HTMLElement>('summary, button[aria-expanded]');
      if (!control) return;
      if (!control.dataset.conversationAnchor && !control.dataset.conversationDisclosure) {
        control.dataset.conversationDisclosure = 'reader-disclosure:' + ++disclosureNumber.current;
      }
      viewport.anchorDisclosure(control);
    }}>
      <div ref={transcriptRef} className="agent-tasks__transcript">{children}</div>
    </div>
    {viewport.showJumpToLatest && <JumpToLatest language={language} onClick={viewport.scrollToLatest}/>}
  </>;
}
