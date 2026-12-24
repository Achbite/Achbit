import { useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import type { LlmReasoningEffort } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { useUiOwner } from '../../ui-ownership/useUiOwner';

const adjustmentKeys = ['ArrowLeft', 'ArrowRight', 'ArrowDown', 'ArrowUp', 'Home', 'End', 'PageUp', 'PageDown'];
const FLOW_RAMP_MS = 1100;
// A slow current (~2 px/s) keeps the same stars drifting between boosts.
// Setting a CSS animation's rate to zero can rewind its transform in WebKit.
const DRIFT_RATE = 0.008;

// Fixed irregular positions keep the same sky across renders. Gaps are 3.5–8.5%
// of the flight path, including the gap between the last star and the first.
// x%, y%, diameter (px), horizontal drift (px), period (s), phase (s).
const stars = [
  [2, 68, 1.6, 2, 3.8, 0.2], [6, 34, 2, -3, 5.3, 3.4],
  [13, 26, 3, 1, 4.2, 1.3], [21.5, 49, 1.6, 4, 6.1, 5.7],
  [26, 72, 1.5, -2, 3.3, 1.5], [32, 35, 2, 3, 5.6, 1.1],
  [40, 61, 1.6, -4, 4.5, 2.9], [43.5, 38, 2.6, -2, 6.3, 4.8],
  [51, 47, 2.4, 3, 3.6, 0.7], [56.5, 72, 1.6, 1, 5.1, 3.3],
  [65, 32, 2, -4, 4.1, 2.1], [69, 65, 1.8, 2, 5.9, 0.8],
  [75, 51, 1.5, 3, 3.1, 0.9], [83, 42, 3.2, -2, 5.5, 3.7],
  [86.5, 68, 1.6, -3, 4.7, 0.1], [94.5, 44, 2.4, 1, 3.5, 1.8],
] as const;

/** Native range over the profile's discrete capabilities. Dragging previews; release commits once. */
export default function ReasoningEffortSlider({ efforts, value, preview, onPreview, disabled, language, subagentsEnabled = false, onSelect }: {
  efforts: readonly LlmReasoningEffort[]; value: LlmReasoningEffort | null; disabled: boolean;
  preview: LlmReasoningEffort | null; onPreview(effort: LlmReasoningEffort | null): void;
  language: UiLanguage; subagentsEnabled?: boolean; onSelect(effort: LlmReasoningEffort): Promise<void>;
}) {
  const identity = useUiOwner('composer.reasoningSlider');
  const slider = useRef<HTMLDivElement>(null);
  const cancelled = useRef(false);
  const playbackRate = useRef(subagentsEnabled ? 1 : 0);
  const [reducedMotion, setReducedMotion] = useState(false);
  const [splash, setSplash] = useState(false);
  const [coastingLayer, setCoastingLayer] = useState<'jet' | 'motes' | null>(null);
  const [saving, setSaving] = useState(false);
  const selected = value === null ? -1 : efforts.indexOf(value);
  const index = preview ? efforts.indexOf(preview) : selected;
  const label = index < 0 ? t(language, 'settings.reasoningControl.choose') : t(language, `settings.llm.effort.${efforts[index]}`);
  const locked = disabled || saving;
  const atMax = index >= 0 && index === efforts.length - 1;
  const confirmedEffort = index >= 0 && index === selected;
  const energized = atMax && confirmedEffort && (subagentsEnabled || coastingLayer === 'jet');
  const flowing = !atMax && index >= 0 && (subagentsEnabled || coastingLayer === 'motes');
  const targetRate = subagentsEnabled && (energized || flowing) ? 1 : 0;

  useLayoutEffect(() => {
    const preference = window.matchMedia('(prefers-reduced-motion: reduce)');
    const syncMotion = () => {
      setReducedMotion(preference.matches);
      if (preference.matches) setSplash(false);
    };
    syncMotion();
    preference.addEventListener('change', syncMotion);
    return () => preference.removeEventListener('change', syncMotion);
  }, []);

  useLayoutEffect(() => {
    const track = slider.current;
    if (!track) return;
    // Horizontal motion keeps its phase. The stars' vertical bob and twinkle have their own clock.
    const animations = track.getAnimations({ subtree: true }).filter(animation =>
      animation instanceof CSSAnimation && /^achbit-reasoning-(flight|flow|shimmer|particle|motes)$/.test(animation.animationName));
    if (reducedMotion || !animations.length) {
      playbackRate.current = targetRate;
      track.style.setProperty('--effort-flow-speed', String(targetRate));
      setCoastingLayer(null);
      return;
    }
    if (subagentsEnabled) setCoastingLayer(energized ? 'jet' : flowing ? 'motes' : null);

    const startRate = energized || flowing ? playbackRate.current : 0;
    const setRate = (rate: number) => {
      playbackRate.current = rate;
      track.style.setProperty('--effort-flow-speed', String(rate));
      const speed = atMax ? DRIFT_RATE + (1 - DRIFT_RATE) * rate : rate;
      for (const animation of animations) animation.updatePlaybackRate(speed);
    };
    setRate(startRate);
    if (startRate === targetRate) {
      if (!subagentsEnabled) setCoastingLayer(null);
      return;
    }

    // A reversal starts at the displayed speed.
    const duration = FLOW_RAMP_MS * Math.sqrt(Math.abs(targetRate - startRate));
    const start = performance.now();
    let frame: number;
    const advance = (now: number) => {
      const progress = Math.min(1, Math.max(0, (now - start) / duration));
      const eased = progress * progress * (3 - 2 * progress);
      setRate(startRate + (targetRate - startRate) * eased);
      if (progress < 1) frame = requestAnimationFrame(advance);
      else if (!subagentsEnabled) setCoastingLayer(null);
    };
    frame = requestAnimationFrame(advance);
    return () => cancelAnimationFrame(frame);
  }, [atMax, energized, flowing, subagentsEnabled, targetRate, reducedMotion]);

  const cancelPreview = () => {
    // Native range inputs can keep sending input and release after losing focus.
    cancelled.current = true;
    onPreview(null);
  };
  const commit = async (next: number) => {
    if (locked || !efforts[next]) return;
    setSaving(true);
    try { await onSelect(efforts[next]); }
    finally { setSaving(false); onPreview(null); }
  };
  return <div ref={slider} className="achbit-reasoning-slider" data-unset={index < 0 || undefined} data-max-effort={atMax || undefined} data-flowing={flowing || undefined} data-energized={energized || undefined}
    style={{ '--effort-progress': `${Math.max(0, index) / Math.max(1, efforts.length - 1) * 100}%` } as CSSProperties}>
    <div className="achbit-reasoning-slider__control">
      <div className="achbit-reasoning-slider__bar" aria-hidden="true">
        <div className="achbit-reasoning-slider__fill" hidden={index <= 0}>
          {atMax && <span className="achbit-reasoning-slider__idle">
            {stars.map(([x, y, size, drift, period, phase]) => <span key={x} style={{
              top: `${y}%`, '--mote-x': x / 100,
            } as CSSProperties}>
              <i style={{ '--mote-scale': size / 4, '--mote-drift': `${drift}px`,
                '--mote-period': `${period}s`, animationDelay: `-${phase}s` } as CSSProperties} />
            </span>)}
          </span>}
        </div>
      </div>
      <div className="achbit-reasoning-slider__ticks" aria-hidden="true">{efforts.map((effort, position) => <i key={effort} data-filled={position <= index || undefined} />)}</div>
      {energized && <>
        <span className="achbit-reasoning-slider__particles" aria-hidden="true">
          {Array.from({ length: 8 }, (_, index) => <i key={index} />)}
        </span>
        <span className="achbit-reasoning-slider__edge-particles" aria-hidden="true">
          {Array.from({ length: 6 }, (_, index) => <i key={index} />)}
        </span>
      </>}
      {atMax && splash && <span className="achbit-reasoning-slider__splash" aria-hidden="true"
        onAnimationEnd={event => { if (event.animationName === 'achbit-reasoning-splash') setSplash(false); }}>
        <i /><i /><i /><i /><i /><i />
      </span>}
      <input {...identity.part('range')} type="range" min={0} max={efforts.length - 1} step={1}
      value={Math.max(0, index)} disabled={disabled && !saving} aria-disabled={locked} aria-busy={saving} aria-label={t(language, 'settings.llm.reasoningEffort')}
      aria-valuetext={label}
      onChange={event => {
        if (locked || cancelled.current) return;
        const next = event.currentTarget.valueAsNumber;
        setSplash(index >= 0 && !atMax && next === efforts.length - 1 && !reducedMotion);
        onPreview(efforts[next]!);
      }}
      onPointerDown={event => {
        cancelled.current = locked;
        if (locked) event.preventDefault();
      }}
      onPointerUp={event => {
        if (!cancelled.current && event.button === 0) void commit(event.currentTarget.valueAsNumber);
      }}
      onPointerCancel={cancelPreview}
      onKeyDown={event => {
        if (event.key === 'Escape') { cancelPreview(); return; }
        if (!adjustmentKeys.includes(event.key)) return;
        if (locked) { event.preventDefault(); return; }
        cancelled.current = false;
        if (index < 0 && ['ArrowLeft', 'ArrowRight', 'ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
          event.preventDefault(); onPreview(event.key === 'End' ? efforts.at(-1)! : efforts[0]!);
        }
      }}
      onKeyUp={event => {
        if (!cancelled.current && adjustmentKeys.includes(event.key)) void commit(event.currentTarget.valueAsNumber);
      }} onBlur={cancelPreview} />
    </div>
  </div>;
}
