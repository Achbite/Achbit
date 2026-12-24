import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { ContextCompositionProjection, ContextUsageProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { useSettingsHelp } from '../settings-center/SettingsHelp';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useViewportBounds } from '../shared/useViewportBounds';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { focusOpenedPanel, useInteractionFocus } from '../shared/interactionFocus';
import { lastCallInputCacheMetric } from '../../utils/providerUsage';
import type { ContextWindowReading } from '../../state/contextWindowReading';
import { buildContextCompositionLayout, CONTEXT_FOCUS_USED_PERCENT } from './contextCompositionLayout';
import {
  buildCapacityMetrics,
  buildCompositionSegments,
  buildRequestSections,
  displayWindow,
  metricValue,
  metricAriaLabel,
  cacheAriaLabel,
  formatItemCount,
  formatTokens,
  formatPercent,
  percentOf,
  type ContextFocusKey,
} from './contextUsageMetrics';

// Rounding must not disguise a nonempty, nearly full, or over-target window.
function windowPercentLabel(percent: number | null): string {
  if (percent === null) return '';
  if (percent > 0 && percent < 1) return '<1%';
  if (percent > 99 && percent < 100) return '>99%';
  if (percent > 100 && percent < 101) return '>100%';
  return `${Math.round(percent)}%`;
}

interface ContextUsageControlProps {
  language: UiLanguage;
  contextUsage: ContextUsageProjection | null;
  contextCompositions: readonly ContextCompositionProjection[];
  retainedReading?: ContextWindowReading | null;
  contextOpen: boolean;
  setContextOpen: React.Dispatch<React.SetStateAction<boolean>>;
  rootRef: React.RefObject<HTMLDivElement | null>;
  onToggle: () => void;
}

export function ContextUsageControl({
  language,
  contextUsage,
  contextCompositions,
  retainedReading,
  contextOpen,
  setContextOpen,
  rootRef,
  onToggle,
}: ContextUsageControlProps) {
  const identity = useUiOwner('composer.context');
  const panelRef = useRef<HTMLElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const interaction = useInteractionFocus();
  useDismissibleLayer({ open: contextOpen, roots: [rootRef], trigger: triggerRef, onDismiss: () => setContextOpen(false) });
  const [hoverContextKey, setHoverContextKey] = useState<ContextFocusKey | null>(null);
  const retained = contextUsage ? null : retainedReading;
  const displayedUsage = contextUsage ?? retained?.usage ?? null;
  const measuredLabel = retained ? t(language, 'agent.context.lastMeasured') : null;
  const used = displayedUsage ? displayedUsage.inputTokens + displayedUsage.outputTokens : 0;
  const contextPercent = displayedUsage ? percentOf(used, displayWindow(displayedUsage)) : null;
  const fill = Math.min(100, contextPercent ?? 0);
  const contextLabel = windowPercentLabel(contextPercent);
  const contextTitle = displayedUsage
    ? t(language, 'agent.context.windowUsage', {
        used: formatTokens(used, language),
        capacity: formatTokens(displayWindow(displayedUsage), language),
      })
    : undefined;
  const reading = [measuredLabel, contextLabel].filter(Boolean).join(' · ');
  const hint = useSettingsHelp(!contextOpen && contextTitle ? [reading, contextTitle].filter(Boolean).join(' · ') : null,
    { compact: true, above: true });
  const contextReceipt = retained ? retained.receipt
    : contextCompositions.find(receipt => receipt.providerRequestId === contextUsage?.providerRequestId) ?? null;
  const capacityMetrics = useMemo(
    () => buildCapacityMetrics(displayedUsage, language),
    [displayedUsage, language],
  );
  const requestSections = useMemo(
    () => buildRequestSections(contextReceipt, language),
    [contextReceipt, language],
  );
  const compositionSegments = useMemo(
    () => buildCompositionSegments(displayedUsage, capacityMetrics, requestSections),
    [capacityMetrics, displayedUsage, requestSections],
  );
  const focusedContextKey = hoverContextKey;
  const activeContextKey = focusedContextKey ?? 'input';
  const compositionLayout = useMemo(
    () => buildContextCompositionLayout(
      compositionSegments.map((segment) => ({
        key: segment.metric.key,
        truePercent: segment.truePercent,
      })),
      focusedContextKey,
    ),
    [compositionSegments, focusedContextKey],
  );
  const focusableCompositionKeys = useMemo(
    () => compositionSegments
      .filter((segment) => segment.metric.key !== 'free' && segment.truePercent > 0)
      .map((segment) => segment.metric.key),
    [compositionSegments],
  );
  const detailMetrics = useMemo(() => {
    const output = capacityMetrics.find((metric) => metric.key === 'output');
    return output ? [...requestSections, output] : requestSections;
  }, [capacityMetrics, requestSections]);
  const activeMetric = [...capacityMetrics, ...requestSections]
    .find((metric) => metric.key === activeContextKey)
    ?? capacityMetrics[0];
  const cache = lastCallInputCacheMetric(displayedUsage);
  const hasContextFacts = Boolean(displayedUsage || contextReceipt);

  // The conversation clips its own overlays, including in split Reader. Measure
  // the anchor, not the animated panel or the height of the scrolling transcript.
  useLayoutEffect(() => {
    const panel = panelRef.current;
    const anchor = rootRef.current;
    const pane = anchor?.closest('.local-agent');
    if (!panel || !anchor || !pane) return;
    const chat = anchor.closest('.local-agent__chat-surface');
    const fit = () => {
      const clip = chat?.classList.contains('local-agent__chat-surface--floating') ? chat : pane;
      const bounds = clip.getBoundingClientRect();
      const button = anchor.getBoundingClientRect();
      panel.style.setProperty('--context-left-room', `${button.right - bounds.left - 8}px`);
      panel.style.setProperty('--context-top-room', `${button.top - bounds.top - 8}px`);
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(pane);
    if (chat) observer.observe(chat);
    observer.observe(anchor);
    const composer = anchor.closest('.local-agent__composer-shell');
    if (composer) observer.observe(composer);
    return () => observer.disconnect();
  }, [contextOpen, hasContextFacts, rootRef]);
  useViewportBounds(panelRef, contextOpen);

  useEffect(() => {
    if (contextOpen && panelRef.current) focusOpenedPanel(panelRef.current, panelRef.current.querySelector('button'), interaction);
  }, [contextOpen, interaction]);

  useEffect(() => {
    if (!hasContextFacts) setContextOpen(false);
  }, [hasContextFacts]);

  useEffect(() => {
    if (!contextOpen) setHoverContextKey(null);
  }, [contextOpen]);

  const interactionProps = (key: ContextFocusKey) => ({
    onPointerEnter: () => setHoverContextKey(key),
    onPointerLeave: () => setHoverContextKey(null),
    onFocus: () => setHoverContextKey(key),
    onBlur: () => setHoverContextKey(null),
  });

  const focusCompositionAtPointer = (event: React.PointerEvent<HTMLButtonElement>) => {
    if (focusableCompositionKeys.length === 0) return;
    const bounds = event.currentTarget.getBoundingClientRect();
    if (bounds.width <= 0) return;
    const pointerPercent = Math.max(
      0,
      Math.min(100, ((event.clientX - bounds.left) / bounds.width) * 100),
    );
    if (pointerPercent >= CONTEXT_FOCUS_USED_PERCENT) {
      setHoverContextKey(null);
      return;
    }
    const slotWidth = CONTEXT_FOCUS_USED_PERCENT / focusableCompositionKeys.length;
    const slotIndex = Math.min(
      focusableCompositionKeys.length - 1,
      Math.floor(pointerPercent / slotWidth),
    );
    setHoverContextKey(focusableCompositionKeys[slotIndex]);
  };

  const moveCompositionFocus = (event: React.KeyboardEvent<HTMLButtonElement>) => {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    if (focusableCompositionKeys.length === 0) return;
    event.preventDefault();
    const currentIndex = focusedContextKey === null
      ? -1
      : focusableCompositionKeys.indexOf(focusedContextKey);
    const direction = event.key === 'ArrowRight' ? 1 : -1;
    const start = currentIndex < 0
      ? (direction > 0 ? -1 : 0)
      : currentIndex;
    const nextIndex = (
      start + direction + focusableCompositionKeys.length
    ) % focusableCompositionKeys.length;
    setHoverContextKey(focusableCompositionKeys[nextIndex]);
  };

  return (
    <>
      <button
        {...identity.action('trigger', 'click')}
        ref={triggerRef}
        type="button"
        className="achbit-session-model__context"
        aria-label={[t(language, 'agent.context.window'), reading].filter(Boolean).join(' · ')}
        aria-expanded={contextOpen}
        aria-haspopup="dialog"
        aria-describedby={hint.helpId}
        disabled={!hasContextFacts}
        {...hint.helpEvents}
        onClick={onToggle}
      >
        {/* A measured zero must stay distinguishable from the unmeasured empty ring. */}
        {contextPercent === 0 ? <span>{contextLabel}</span> : (
          <svg aria-hidden="true" width="16" height="16" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="3.05">
            <circle cx="10" cy="10" r="8" opacity={contextPercent === null ? 0.28 : 0.2} />
            {contextPercent !== null && (
              <circle cx="10" cy="10" r="8" pathLength="100" strokeDasharray="100 100" strokeDashoffset={100 - fill}
                strokeLinecap="round" transform="rotate(-90 10 10)" />
            )}
          </svg>
        )}
      </button>
      {hint.help}
      {contextOpen && hasContextFacts && (
        <section
          {...identity.part('panel')}
          ref={panelRef}
          tabIndex={-1}
          data-native-overlay
          className="achbit-session-model__context-popover"
          role="dialog"
          aria-label={t(language, 'agent.context.window')}
        >
          <header>
            <strong>{t(language, 'agent.context.window')}</strong>
          </header>
          <div className="achbit-session-model__context-body">
            <div className="achbit-session-model__context-total">
              <span>{measuredLabel ?? t(language, 'agent.context.used')}</span>
              <strong>{contextTitle}</strong>
              <span>{contextLabel}</span>
            </div>
            <div
              {...identity.part('capacity')}
              className="achbit-session-model__usage-track"
              role="progressbar"
              aria-label={contextTitle}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={contextPercent === null ? undefined : Math.round(fill)}
              aria-valuetext={contextLabel || undefined}
            >
              <span style={{ width: `${fill}%` }} />
            </div>

            <div {...identity.part('composition')} className="achbit-session-model__composition-stage">
              {displayedUsage ? (
                <button
                  type="button"
                  className={[
                    'achbit-session-model__composition-bar',
                    compositionLayout.focused ? 'is-focused' : '',
                  ].filter(Boolean).join(' ')}
                  aria-label={`${t(language, 'agent.context.composition')}: ${metricAriaLabel(activeMetric, language)}`}
                  onPointerMove={focusCompositionAtPointer}
                  onPointerLeave={() => setHoverContextKey(null)}
                  onFocus={() => {
                    if (focusedContextKey === null) setHoverContextKey(focusableCompositionKeys[0] ?? null);
                  }}
                  onBlur={() => setHoverContextKey(null)}
                  onKeyDown={moveCompositionFocus}
                >
                  {compositionSegments.map((segment, index) => (
                    <span
                      key={segment.metric.key}
                      className={[
                        'achbit-session-model__composition-segment',
                        compositionLayout.focused
                          && segment.metric.key === focusedContextKey
                          ? 'is-active'
                          : '',
                      ].filter(Boolean).join(' ')}
                      data-context-key={segment.metric.key}
                      style={{ width: `${compositionLayout.widths[index] ?? 0}%` }}
                    />
                  ))}
                </button>
              ) : (
                <div className="achbit-session-model__composition-bar achbit-session-model__composition-bar--unknown">
                  {t(language, 'common.notAvailable')}
                </div>
              )}
            </div>

            <div className="achbit-session-model__context-detail" aria-live="polite">
              <span data-context-key={activeMetric.key} />
              <div>
                <strong>{activeMetric.label}</strong>
                {activeMetric.itemCount !== undefined && (
                  <small>{formatItemCount(activeMetric.itemCount, language)}</small>
                )}
              </div>
              <span>{metricValue(activeMetric, language)}</span>
            </div>

            <div {...identity.part('cache')} className="achbit-session-model__cache">
              <div className="achbit-session-model__cache-head">
                <strong>
                  {t(language, retained ? 'agent.context.measuredInputCache' : 'agent.context.inputCache')}
                  {cache && !cache.complete && ` · ${t(language, 'agent.context.cachePartial', {
                    reported: cache.reportedCallCount,
                    calls: cache.providerCallCount,
                  })}`}
                </strong>
                <span>{cache
                  ? `${formatPercent(cache.hitPercent)}%`
                  : t(language, 'common.notAvailable')}</span>
              </div>
              {cache ? (
                <>
                  <div
                    className="achbit-session-model__cache-track"
                    role="img"
                    aria-label={cacheAriaLabel(cache, language)}
                  >
                    <span style={{ width: `${cache.hitPercent}%` }} />
                    <span />
                  </div>
                  <div className="achbit-session-model__cache-legend">
                    <span>{t(language, 'agent.context.cacheHit')} {formatTokens(cache.hitTokens, language)}</span>
                    <span>{t(language, 'agent.context.cacheMiss')} {formatTokens(cache.missTokens, language)}</span>
                  </div>
                </>
              ) : (
                <div className="achbit-session-model__cache-empty">
                  {t(language, 'common.notAvailable')}
                </div>
              )}
            </div>

            <div className="achbit-session-model__context-sections">
              {detailMetrics.length > 0
                ? detailMetrics.map((section) => (
                    <button
                      type="button"
                      key={section.key}
                      {...identity.part(`section.${section.key}`)}
                      data-context-key={section.key}
                      className={section.key === activeContextKey ? 'is-active' : ''}
                      {...interactionProps(section.key)}
                    >
                      <span />
                      <strong>{section.label}</strong>
                      <small>{section.itemCount === undefined
                        ? ''
                        : formatItemCount(section.itemCount, language)}</small>
                      <span>{metricValue(section, language)}</span>
                    </button>
                  ))
                : (
                    <div className="achbit-session-model__context-sections-empty">
                      {t(language, 'common.notAvailable')}
                    </div>
                  )}
            </div>
          </div>
        </section>
      )}
    </>
  );
}
