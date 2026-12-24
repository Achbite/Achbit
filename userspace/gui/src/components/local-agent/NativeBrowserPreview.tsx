import { BrowserChrome } from './BrowserChrome';
import { browserLayoutActivation, browserOverlaySelector, measureBrowserSurface } from './nativeBrowserLayout';
import { NativeBrowserControl } from './NativeBrowserControl';
import { t } from '../../i18n';
import { useUiLanguage } from '../../useUiLanguage';
import { useEffect, useEffectEvent, useRef, useState } from 'react';
import {
  nativeBrowserCommand,
  nativeHostBinding,
  listenNativePages,
  type NativeHostBinding,
  type NativePage,
} from '../../services/nativeBrowser';
import { Button } from '../../ui-components';
import { createBrowserReviewReader } from './browserReviewDelivery';
import { type BrowserAnnotation, type BrowserReviewEdit } from './browserReview';

// The native document cannot inherit workbench tokens. Refresh its palette
// with the existing review poll so a theme change cannot reset a draft.
function reviewPalette() {
  const theme = getComputedStyle(document.documentElement);
  const color = (token: string) => theme.getPropertyValue('--ac-' + token).trim();
  return {
    accent: color('accent'), contrast: color('accent-contrast'), paper: color('surface-raised'),
    ink: color('foreground-strong'), muted: color('muted'),
  };
}

export function NativeBrowserPreview({
  sessionId,
  active,
  activation = null,
  onClosed,
  onRequestClose,
  onReady,
  previewId,
  onReview,
  reviewEdit,
}: {
  sessionId: string;
  active: boolean;
  activation?: NativePage | null;
  onClosed(): void;
  onRequestClose(): Promise<void>;
  onReady(page: NativePage, binding: NativeHostBinding): void;
  previewId: string;
  onReview?: (annotation: BrowserAnnotation, previewId: string, screenshot?: string) => void;
  reviewEdit?: BrowserReviewEdit | null;
}) {
  const callbacks = useRef({ onClosed, onReady, onReview, sessionId, previewId, active });
  callbacks.current = { onClosed, onReady, onReview, sessionId, previewId, active };
  const surface = useRef<HTMLDivElement>(null);
  const owner = useRef<{ binding: NativeHostBinding; page: NativePage; sequence: number; supportsChatOverlay: boolean; layoutKey?: string; pending?: Promise<NativePage> } | null>(
    null,
  );
  const language = useUiLanguage();
  const [page, setPage] = useState<NativePage | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [retryReview, setRetryReview] = useState<(() => void) | null>(null);
  const [reviewing, setReviewing] = useState(false);
  const exitReview = useRef<(() => void) | null>(null);
  const [reviewOptions, setReviewOptions] = useState<{ annotation?: BrowserAnnotation }>({});
  const handledEdit = useRef<string | null>(null);
  const startReview = () => { setError(null); setReviewOptions({}); setReviewing(true); };
  useEffect(() => {
    if (!reviewEdit || !active || page?.status !== 'ready' || handledEdit.current === reviewEdit.requestId) return;
    handledEdit.current = reviewEdit.requestId;
    setError(null);
    setReviewOptions({ annotation: reviewEdit.annotation });
    setReviewing(true);
  }, [reviewEdit?.requestId, active, page?.status]);
  const command = async <T = NativePage,>(input: Record<string, unknown>) => {
    if (!owner.current) throw new Error('Browser page is not ready.');
    return nativeBrowserCommand<T>(owner.current.binding, {
      previewId: owner.current.page.previewId,
      ...input,
    });
  };
  const activationId = page ? browserLayoutActivation(page, activation) : 0;
  // Read the latest committed activation without restarting a review in progress.
  const updateLayout = useEffectEvent(async () => {
    const current = owner.current;
    if (!surface.current || !current) return null;
    const layout = measureBrowserSurface(surface.current, active, current.supportsChatOverlay);
    const key = JSON.stringify([layout, activationId]);
    if (current.layoutKey === key && current.pending) return current.pending;
    current.layoutKey = key;
    const input = { action: 'layout', previewId: current.page.previewId, ...layout,
      surfaceGeneration: current.page.surface.generation, sequence: ++current.sequence,
      activationId };
    const next = nativeBrowserCommand<NativePage>(current.binding, input);
    current.pending = next;
    try { return await next; }
    catch (error) { if (current.pending === next) current.layoutKey = undefined; throw error; }
  });
  useEffect(() => {
    let ended = false;
    const create = async () => {
      const binding = await nativeHostBinding();
      if (ended) return;
      if (!binding) throw new Error('Native browser requires the desktop GUI Host.');
      binding.sessionId = sessionId;
      const page = await nativeBrowserCommand<NativePage & { surface: { supportsChatOverlay?: boolean } }>(
        binding,
        { action: 'bindSurface', previewId },
      );
      if (ended) {
        await nativeBrowserCommand(binding, { action: 'layout', previewId, visible: false, reason: 'unmounted', surfaceGeneration: page.surface.generation, sequence: 1 });
        return;
      }
      owner.current = { binding, page, sequence: 0, supportsChatOverlay: page.surface.supportsChatOverlay === true };
      setPage(page);
      callbacks.current.onReady(page, binding);
    };
    void create().catch((reason: unknown) => {
      if (!ended) setError(String(reason));
    });
    return () => {
      ended = true;
      const current = owner.current;
      owner.current = null;
      if (current)
        void nativeBrowserCommand(current.binding, {
          action: 'layout',
          previewId: current.page.previewId,
          visible: false, reason: 'unmounted', surfaceGeneration: current.page.surface.generation, sequence: ++current.sequence,
        }).catch(console.error);
    };
  }, [sessionId, previewId]);
  useEffect(() => {
    let ended = false;
    let unlisten: (() => void) | undefined;
    void listenNativePages((next) => {
      if (ended || next.previewId !== owner.current?.page.previewId) return;
      owner.current.page = { ...next, surface: { ...next.surface, generation: owner.current.page.surface.generation } };
      setPage(next);
      if (next.status === 'closed') {
        owner.current = null;
        callbacks.current.onClosed();
      } else callbacks.current.onReady(next, owner.current.binding);
    })
      .then((dispose) => {
        if (ended) dispose();
        else unlisten = dispose;
      })
      .catch((reason) => setError(String(reason)));
    return () => {
      ended = true;
      unlisten?.();
    };
  }, [sessionId]);
  useEffect(() => {
    if (!page || !surface.current) return;
    if (!active) {
      void updateLayout().catch(reason => setError(String(reason)));
      return;
    }
    let ended = false;
    let scheduled = 0;
    const layout = () => {
      if (scheduled) return;
      scheduled = requestAnimationFrame(() => {
        scheduled = 0;
        if (ended || !surface.current || !owner.current) return;
        void updateLayout().catch((reason: unknown) => {
          if (!ended) setError(String(reason));
        });
      });
    };
    const onScroll = ({ target }: Event) => {
      if (!(target instanceof Element) || target.contains(surface.current) || target.querySelector(browserOverlaySelector)) layout();
    };
    const resize = new ResizeObserver(layout);
    resize.observe(surface.current);
    const mutations = new MutationObserver(records => {
      // Ignore transcript streaming and other unrelated changes inside the workbench.
      for (const record of records) {
        const target = record.target;
        if (!(target instanceof Element) || target.contains(surface.current)
          || record.attributeName === 'data-native-overlay' || target.closest(browserOverlaySelector)
          || (record.type === 'attributes' && (record.attributeName === 'open' || record.attributeName === 'aria-modal' || target.querySelector(browserOverlaySelector)))
          || [...record.addedNodes, ...record.removedNodes].some(node => node instanceof Element &&
            (node.matches(browserOverlaySelector) || node.querySelector(browserOverlaySelector)))) {
          layout();
          break;
        }
      }
    });
    mutations.observe(document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ['open', 'aria-modal', 'class', 'hidden', 'style', 'data-native-overlay'],
    });
    window.addEventListener('resize', layout);
    window.addEventListener('scroll', onScroll, true);
    layout();
    return () => {
      ended = true;
      cancelAnimationFrame(scheduled);
      resize.disconnect();
      mutations.disconnect();
      window.removeEventListener('resize', layout);
      window.removeEventListener('scroll', onScroll, true);
    };
  }, [page?.previewId, page?.status, active, activationId]);
  const act = async (action: Record<string, unknown>) => {
    setBusy(true);
    setError(null);
    try {
      const next = await command(action);
      setPage(next);
      if (owner.current) {
        owner.current.page = next;
        callbacks.current.onReady(next, owner.current.binding);
      }
      return next;
    } catch (reason) {
      setError(String(reason));
      return null;
    } finally {
      setBusy(false);
    }
  };
  useEffect(() => {
    if (!reviewing || !active || page?.status !== 'ready' || !owner.current) return;
    const current = owner.current;
    if (current.binding.sessionId !== sessionId || current.page.previewId !== previewId) return;
    let ended = false, timer = 0;
    const isCurrent = () => !ended && owner.current === current && callbacks.current.active
      && callbacks.current.sessionId === sessionId && callbacks.current.previewId === previewId;
    const reviewId = crypto.randomUUID();
    const request = <T,>(input: Record<string, unknown>) => nativeBrowserCommand<T>(current.binding, {
      previewId: current.page.previewId, reviewId, ...input,
      ...(input.action === 'reviewStart' || input.action === 'reviewRead' ? { palette: reviewPalette() } : {}),
    });
    const readReview = createBrowserReviewReader({
      request, isCurrent,
      deliver: (note, image) => callbacks.current.onReview?.(note, previewId, image),
    });
    // Startup and each capture own the reader until completion. A toolbar
    // exit during either must not race the pending screenshot or its receipt.
    let reading = true, exiting = false;
    const resume = () => {
      if (!isCurrent()) return;
      setRetryReview(null);
      setError(null);
      void read();
    };
    const read = async () => {
      if (reading || !isCurrent()) return;
      reading = true;
      clearTimeout(timer);
      try {
        const exit = exiting;
        let state = await readReview({ exit });
        if (!exit && exiting && state?.active) state = await readReview({ exit: true });
        if (!state || !isCurrent()) return;
        if (state.active) timer = window.setTimeout(read, 400);
        else setReviewing(false);
      } catch (reason) {
        if (isCurrent()) {
          setError(String(reason));
          setRetryReview(() => resume);
        }
      } finally { reading = false; }
    };
    exitReview.current = () => {
      exiting = true;
      resume();
    };
    const begin = async () => {
      // Reopening a draft can mount a hidden native page. Its layout must be
      // acknowledged before the review command checks visibility and geometry.
      const displayed = await updateLayout();
      if (!isCurrent()) return;
      if (!displayed?.visible) throw new Error(t(language, 'reader.annotation.covered'));
      await request({ action: 'reviewStart', labels: Object.fromEntries(
        ['annotation', 'comment', 'placeholder', 'cancel', 'save', 'hint', 'pageChanged', 'viewportChanged', 'notVisible'].map(key => [key, t(language, `reader.annotation.${key}`)])), ...reviewOptions });
      reading = false;
      if (!ended) void read();
      else void request({ action: 'reviewEnd' }).catch(console.error);
    };
    void begin().catch(reason => {
      if (!isCurrent()) return;
      setError(String(reason));
      setReviewing(false);
    });
    return () => {
      ended = true; exitReview.current = null; clearTimeout(timer); setRetryReview(null);
      void readReview.stop().catch(console.error);
    };
  }, [reviewing, active, sessionId, previewId, page?.previewId, page?.status, language, reviewOptions]);
  return (
    <section className="native-browser-preview" data-chat-overlay={owner.current?.supportsChatOverlay}>
      <BrowserChrome page={page} active={active} busy={busy} language={language} reviewing={reviewing}
        onAction={act} onError={setError} onReview={onReview ? startReview : undefined}
        onExitReview={() => exitReview.current ? exitReview.current() : setReviewing(false)}
        onFind={(text, backwards) => command<{ found: boolean }>({ action: 'find', text, backwards })}
        onEndFind={() => command({ action: 'endFind' })}
        onFocusChrome={() => command({ action: 'focusChrome' })}
        onFocusPage={() => { void command({ action: 'focus' }).catch(reason => setError(String(reason))); }}
        onClose={onRequestClose}
        control={page?.control && owner.current ? <NativeBrowserControl key={page.previewId}
          binding={owner.current.binding} previewId={page.previewId} language={language} onError={setError} /> : null} />
      {(error || page?.loadError) && <p role="alert" className="local-agent__resource-error">
        {error || page?.loadError}
        {retryReview && <Button size="compact" onClick={retryReview}>{t(language, 'achbitGui.statusAction.retry')}</Button>}
      </p>}
      <div
        className="native-browser-preview__surface"
        ref={surface}
        onFocus={() =>
          void command({ action: 'focus' }).catch((reason) => setError(String(reason)))
        }
        tabIndex={0}
      />
      {!page && !error && <small role="status">{t(language, 'reader.creating')}</small>}
    </section>
  );
}
