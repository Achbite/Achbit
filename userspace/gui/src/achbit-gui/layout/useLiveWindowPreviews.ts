import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { computerPreviewSources, PREVIEW_POSITION_MAX_MS, readDesktopWindows, reconcilePreviewWindows, type BrowserPreviewTarget, type ComputerPreview, type PreviewReply } from '../../services/computerPreview';
import { hasNativeBrowser, nativeBrowserCommand, nativeHostBinding } from '../../services/nativeBrowser';

type Views = { desktop: Map<string, ComputerPreview>; browser: Map<string, ComputerPreview<BrowserPreviewTarget>> };
const empty = (): Views => ({desktop:new Map(), browser:new Map()});

/** Stale requests cannot republish into another run. Each native lane owns its own cursor and timer. */
export function useLiveWindowPreviews(sessionId: string | null, runId: string | null, concealed: boolean) {
  const owner = JSON.stringify([sessionId, runId]);
  const paused = useRef(concealed);
  const forgetPosition = useRef<(() => void) | undefined>(undefined);
  useLayoutEffect(() => { paused.current = concealed; if (concealed) forgetPosition.current?.(); }, [concealed]);
  const [result, setResult] = useState(() => ({ owner, ...empty() }));
  useEffect(() => {
    const views = empty(); setResult({ owner, ...views });
    if (!sessionId || !runId || !hasNativeBrowser() || !computerPreviewSources(navigator.platform).desktop) return;
    const session = sessionId, run = runId, abort = new AbortController();
    const timers = new Set<ReturnType<typeof setTimeout>>();
    let visibilityGeneration = 0, expiryTimer: ReturnType<typeof setTimeout> | undefined;
    function publish() {
      if (abort.signal.aborted) return;
      clearTimeout(expiryTimer);
      const now = Date.now(); let earliest = Infinity;
      let desktop = views.desktop;
      for (const [key, view] of views.desktop) {
        if (!view.pointer) continue;
        if (!document.hidden && !paused.current && view.pointer.expiresAt > now && view.pointer.expiresAt <= now + PREVIEW_POSITION_MAX_MS) {
          earliest = Math.min(earliest, view.pointer.expiresAt);
        } else {
          if (desktop === views.desktop) desktop = new Map(desktop);
          desktop.set(key, { ...view, pointer: undefined });
        }
      }
      views.desktop = desktop;
      if (Number.isFinite(earliest)) expiryTimer = setTimeout(publish, Math.max(0, earliest - Date.now()));
      setResult({ owner, ...views });
    }
    // Frames may remain cached while hidden; a reply begun before concealment cannot reintroduce its position.
    const visibilityChanged = () => { visibilityGeneration++; publish(); };
    forgetPosition.current = visibilityChanged;
    document.addEventListener('visibilitychange', visibilityChanged);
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
      const started = Date.now(), generation = visibilityGeneration;
      try { const reply = await readDesktopWindows(session, run, views.desktop, abort.signal);
        if (!abort.signal.aborted && generation === visibilityGeneration) views.desktop = reconcilePreviewWindows('desktop', views.desktop, reply, started);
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
    return () => {
      abort.abort(); timers.forEach(clearTimeout); clearTimeout(expiryTimer);
      document.removeEventListener('visibilitychange', visibilityChanged); forgetPosition.current = undefined;
    };
  }, [owner, sessionId, runId]);
  return result.owner === owner ? result : empty();
}
