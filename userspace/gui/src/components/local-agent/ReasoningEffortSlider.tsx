import { useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import type { LlmReasoningEffort } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { useUiOwner } from '../../ui-ownership/useUiOwner';

const FLOW_START_RATE = 0.12;
const FLOW_RAMP_MS = 1100;
const FLOW_BRAKE_MS = 220;
// Leave two frames at rest before the menu unmounts.
export const FLOW_EXIT_MS = FLOW_BRAKE_MS + 40;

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
      <div className="achbit-reasoning-slider__bar" aria-hidden="true"><div className="achbit-reasoning-slider__fill" /></div>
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
