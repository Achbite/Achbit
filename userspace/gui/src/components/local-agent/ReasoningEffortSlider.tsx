import { useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import type { LlmReasoningEffort } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { useUiOwner } from '../../ui-ownership/useUiOwner';

const FLOW_START_RATE = 0.12;
const FLOW_RAMP_MS = 1100;
const FLOW_BRAKE_MS = 220;
// Leave two frames at rest before the menu unmounts.
export const FLOW_EXIT_MS = FLOW_BRAKE_MS + 40;

// Fixed seeds keep the sky stable on re-render. Neither phase nor speed follows
// the order of the stars, so adjacent points can drift past one another.
// x%, y%, diameter (px), horizontal drift (px), period (s), phase (s).
const idleMotes = [
  [5, 68, 1.6, 2, 3.8, 0.2], [9, 34, 2, -3, 5.3, 3.4],
  [13, 26, 3, 1, 4.2, 1.3], [20, 49, 1.6, 4, 6.1, 5.7],
  [26, 72, 1.5, -2, 3.3, 1.5], [32, 35, 2, 3, 5.6, 1.1],
  [39, 61, 1.6, -4, 4.5, 2.9], [45, 38, 2.6, -2, 6.3, 4.8],
  [54, 47, 2.4, 3, 3.6, 0.7], [55, 72, 1.6, 1, 5.1, 3.3],
  [63, 32, 2, -4, 4.1, 2.1], [66, 65, 1.8, 2, 5.9, 0.8],
  [73, 51, 1.5, 3, 3.1, 0.9], [81, 42, 3.2, -2, 5.5, 3.7],
  [90, 68, 1.6, -3, 4.7, 0.1], [97, 44, 2.4, 1, 3.5, 1.8],
] as const;

/** Native range over the profile's discrete capabilities. Dragging previews; release commits once. */
export default function ReasoningEffortSlider({ efforts, value, disabled, language, subagentsEnabled = false, subagentEnableRequest = 0, exiting = false, onSelect }: {
  efforts: readonly LlmReasoningEffort[]; value: LlmReasoningEffort | null; disabled: boolean;
  language: UiLanguage; subagentsEnabled?: boolean; subagentEnableRequest?: number; exiting?: boolean; onSelect(effort: LlmReasoningEffort): Promise<void>;
}) {
  const identity = useUiOwner('composer.reasoningSlider');
  const slider = useRef<HTMLDivElement>(null);
  // A newly opened panel has already missed any earlier enable click.
  const consumedEnableRequest = useRef(subagentEnableRequest);
  const playbackRate = useRef(1);
  const [coastingLayer, setCoastingLayer] = useState<'jet' | 'motes' | null>(null);
  const [draft, setDraft] = useState<number | null>(null);
  const [saving, setSaving] = useState(false);
  const selected = value === null ? -1 : efforts.indexOf(value);
  const index = draft ?? selected;
  const label = index < 0 ? t(language, 'settings.reasoningControl.choose') : t(language, `settings.llm.effort.${efforts[index]}`);
  const locked = disabled || saving;
  const atMax = index >= 0 && index === efforts.length - 1;
  const confirmedEffort = index >= 0 && index === selected;
  const energized = atMax && confirmedEffort && (subagentsEnabled || coastingLayer === 'jet');
  const flowing = !atMax && index >= 0 && (subagentsEnabled || coastingLayer === 'motes');
  const braking = exiting || (!subagentsEnabled && (energized || flowing));

  useLayoutEffect(() => {
    const track = slider.current;
    if (!track) return;
    if (!confirmedEffort || !subagentEnableRequest) consumedEnableRequest.current = subagentEnableRequest;
    const launch = confirmedEffort && subagentsEnabled && consumedEnableRequest.current !== subagentEnableRequest;
    if (launch) consumedEnableRequest.current = subagentEnableRequest;

    const animations = track.getAnimations({ subtree: true }).filter(animation =>
      animation instanceof CSSAnimation && animation.animationName.startsWith('achbit-reasoning-'));
    if (!animations.length) {
      setCoastingLayer(null);
      playbackRate.current = 1;
      return;
    }
    // Keep the same moving particles mounted until they have coasted to rest.
    if (subagentsEnabled) setCoastingLayer(energized ? 'jet' : flowing ? 'motes' : null);
    else if (!energized && !flowing) setCoastingLayer(null);
    const startRate = braking ? playbackRate.current : launch ? FLOW_START_RATE : 1;
    const targetRate = braking ? 0 : 1;
    playbackRate.current = startRate;
    for (const animation of animations) animation.playbackRate = startRate;
    if (!braking && !launch) return;

    const duration = braking ? FLOW_BRAKE_MS : FLOW_RAMP_MS;
    const start = performance.now();
    track.style.setProperty('--effort-flow-speed', String(startRate));
    let frame: number;
    const advance = (now: number) => {
      const progress = Math.min(1, Math.max(0, (now - start) / duration));
      const eased = progress * progress * (3 - 2 * progress);
      const rate = startRate + (targetRate - startRate) * eased;
      playbackRate.current = rate;
      track.style.setProperty('--effort-flow-speed', String(rate));
      for (const animation of animations) animation.updatePlaybackRate(rate);
      if (progress < 1) frame = requestAnimationFrame(advance);
      else if (braking && !exiting) setCoastingLayer(null);
    };
    frame = requestAnimationFrame(advance);
    return () => {
      cancelAnimationFrame(frame);
      track.style.removeProperty('--effort-flow-speed');
    };
  }, [confirmedEffort, energized, flowing, braking, exiting, subagentsEnabled, subagentEnableRequest]);

  const commit = async (next: number) => {
    if (locked || !efforts[next]) return;
    setSaving(true);
    try { await onSelect(efforts[next]); }
    finally { setSaving(false); setDraft(null); }
  };
  return <div ref={slider} className="achbit-reasoning-slider" data-unset={index < 0 || undefined} data-max-effort={atMax || undefined} data-flowing={flowing || undefined} data-exiting={exiting || undefined} data-energized={energized || undefined}
    style={{ '--effort-progress': `${Math.max(0, index) / Math.max(1, efforts.length - 1) * 100}%` } as CSSProperties}>
    <div className="achbit-reasoning-slider__control">
      <div className="achbit-reasoning-slider__bar" aria-hidden="true">
        <div className="achbit-reasoning-slider__fill">
          {atMax && !energized && <span className="achbit-reasoning-slider__idle">
            {idleMotes.map(([x, y, size, drift, period, phase]) => <i key={x} style={{
              left: `${x}%`, top: `${y}%`, '--mote-scale': size / 4, '--mote-drift': `${drift}px`,
              '--mote-period': `${period}s`, animationDelay: `-${phase}s`,
            } as CSSProperties} />)}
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
      <input {...identity.part('range')} type="range" min={0} max={efforts.length - 1} step={1}
      value={Math.max(0, index)} disabled={disabled && !saving} aria-disabled={locked} aria-busy={saving} aria-label={t(language, 'settings.llm.reasoningEffort')}
      aria-valuetext={label}
      onChange={event => { if (!locked) setDraft(event.currentTarget.valueAsNumber); }}
      onPointerDown={event => { if (locked) event.preventDefault(); }}
      onPointerUp={event => { if (event.button === 0) void commit(event.currentTarget.valueAsNumber); }}
      onPointerCancel={() => setDraft(null)}
      onKeyDown={event => {
        if (event.key === 'Escape') { setDraft(null); return; }
        if (locked && ['ArrowLeft', 'ArrowRight', 'ArrowDown', 'ArrowUp', 'Home', 'End', 'PageUp', 'PageDown'].includes(event.key)) {
          event.preventDefault(); return;
        }
        if (index < 0 && ['ArrowLeft', 'ArrowRight', 'ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
          event.preventDefault(); setDraft(event.key === 'End' ? efforts.length - 1 : 0);
        }
      }}
      onKeyUp={event => {
        if (['ArrowLeft', 'ArrowRight', 'ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) void commit(event.currentTarget.valueAsNumber);
      }} onBlur={() => setDraft(null)} />
    </div>
  </div>;
}
