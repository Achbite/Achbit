import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { computerPreviewSources, readDesktopWindows, reconcilePreviewWindows, type BrowserPreviewTarget, type ComputerPreview, type PreviewReply } from '../../services/computerPreview';
import { hasNativeBrowser, nativeBrowserCommand, nativeHostBinding } from '../../services/nativeBrowser';

type Views = { desktop: Map<string, ComputerPreview>; browser: Map<string, ComputerPreview<BrowserPreviewTarget>> };
const empty = (): Views => ({desktop:new Map(), browser:new Map()});

/** Stale requests cannot republish into another run. Each native lane owns its own cursor and timer. */
export function useLiveWindowPreviews(sessionId: string | null, runId: string | null, concealed: boolean) {
  const owner = JSON.stringify([sessionId, runId]);
  const paused = useRef(concealed);
  useLayoutEffect(() => { paused.current = concealed; }, [concealed]);
  const [result, setResult] = useState(() => ({ owner, ...empty() }));
  useEffect(() => {
    const views = empty(); setResult({ owner, ...views });
    if (!sessionId || !runId || !hasNativeBrowser() || !computerPreviewSources(navigator.platform).desktop) return;
    const session = sessionId, run = runId, abort = new AbortController();
    const timers = new Set<ReturnType<typeof setTimeout>>();
    const publish = () => { if (!abort.signal.aborted) setResult({ owner, ...views }); };
    function poll(read: () => Promise<void>, delay: number) {
      async function again() {
        if (abort.signal.aborted) return;
        if (!document.hidden && !paused.current) await read();
        if (abort.signal.aborted) return;
        const timer = setTimeout(() => { timers.delete(timer); void again(); }, delay); timers.add(timer);
      }
      void again();
    }
    poll(async () => {
      try { const reply = await readDesktopWindows(session, run, views.desktop, abort.signal);
        if (!abort.signal.aborted) views.desktop = reconcilePreviewWindows('desktop', views.desktop, reply);
      } catch (reason) { if (!abort.signal.aborted) views.desktop = reconcilePreviewWindows('desktop', views.desktop, {state:'failed',reason:String(reason)}); }
      publish();
    }, 250);
    void nativeHostBinding().then(binding => {
      if (!binding || abort.signal.aborted) return;
      const bound = { ...binding, sessionId: session };
      let afterPreviewId: string | undefined;
      poll(async () => {
        try { const reply = await nativeBrowserCommand<PreviewReply<BrowserPreviewTarget>>(bound,{action:'controlPreview',runId:run,allWindows:true,afterPreviewId});
          if ('windows' in reply) afterPreviewId = reply.sampledPreviewId;
          if (!abort.signal.aborted) views.browser = reconcilePreviewWindows('browser', views.browser, reply);
        } catch(reason) { if (!abort.signal.aborted) views.browser = reconcilePreviewWindows('browser',views.browser,{state:'failed',reason:String(reason)}); }
        publish();
      }, 250);
    }).catch(reason => { if (!abort.signal.aborted) { views.browser.set('browser',{state:'failed',reason:String(reason)}); publish(); } });
    return () => { abort.abort(); timers.forEach(clearTimeout); };
  }, [owner, sessionId, runId]);
  return result.owner === owner ? result : empty();
}
