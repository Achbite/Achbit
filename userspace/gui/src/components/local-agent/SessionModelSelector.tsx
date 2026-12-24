import { connectedModelReasoningEfforts } from '@achbit/protocol';
import React, { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import type { ContextCompositionProjection, ContextUsageProjection, LlmProviderProfile, ModelConnection, LlmReasoningEffort } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { ContextUsageControl } from './ContextUsageControl';
import type { ContextWindowReading } from '../../state/contextWindowReading';
import { UiRegion } from '../../ui-plugins/UiRegion';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useDisplayTheme } from '../../ui-plugins/UiPlugins';
import { UiIcon as AchbitShellIcon, Button, IconButton, SegmentedControl } from '../../ui-components';
import { useInterfaceReloadGuard } from '../../services/interfaceReload';
import ReasoningEffortSlider from './ReasoningEffortSlider';
import { REASONING_CONTROL_SETTING, reasoningControlStyle, type ReasoningControlStyle } from './reasoningControlStyle';
import { useOpenModelSettings } from '../settings-center/modelSettingsNavigation';
import { useSettingsHelp } from '../settings-center/SettingsHelp';
import { useSettingsStore } from '../../state/settingsStore';
import { useConversationSubagents } from '../shared/useConversationSubagents';
import { focusOpenedPanel, returnFocusTo, useInteractionFocus } from '../shared/interactionFocus';
import { usePanePresence } from '../shared/usePanePresence';
import { useViewportBounds } from '../shared/useViewportBounds';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { nextEnabledIndex } from '../shared/keyboardNavigation';

interface SessionModelSelectorProps {
  language: UiLanguage;
  profiles: readonly LlmProviderProfile[];
  connections?: readonly ModelConnection[];
  selectedProfileId: string | null;
  reasoningEffortOverride: LlmReasoningEffort | null;
  contextUsage: ContextUsageProjection | null;
  contextCompositions: readonly ContextCompositionProjection[];
  retainedReading?: ContextWindowReading | null;
  busy?: boolean;
  confirmed: boolean;
  requestedPanel?: { kind: 'model' | 'context'; sequence: number } | null;
  onSelect(profileId: string, effort: LlmReasoningEffort | null): Promise<void>;
}

export default function SessionModelSelector({ language, profiles, connections = [], selectedProfileId,
  reasoningEffortOverride, contextUsage, contextCompositions, retainedReading, busy = false, confirmed, requestedPanel, onSelect }: SessionModelSelectorProps) {
  const identity = useUiOwner('composer.modelSelector');
  const [open, setOpen] = useState(false);
  const interaction = useInteractionFocus();
  const [choosingModel, setChoosingModel] = useState(false);
  const [candidateId, setCandidateId] = useState<string | null>(null);
  const [previewEffort, setPreviewEffort] = useState<LlmReasoningEffort | null>(null);
  const [contextOpen, setContextOpen] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const openModelSettings = useOpenModelSettings();
  useEffect(() => {
    if (!requestedPanel) return;
    setCandidateId(null);
    setContextOpen(requestedPanel.kind === 'context');
    setOpen(requestedPanel.kind === 'model');
    setChoosingModel(requestedPanel.kind === 'model');
  }, [requestedPanel]);
  const defaults = useSettingsStore(state => state.effectiveSettings);
  const subagents = useConversationSubagents();
  useInterfaceReloadGuard(false, t(language, 'settings.subagents.title'), subagents.saving);
  let controlStyle: ReasoningControlStyle | null = null, styleError: string | null = null;
  try { controlStyle = reasoningControlStyle(defaults[REASONING_CONTROL_SETTING]); } catch (cause) { styleError = String(cause); }
  const rootRef = useRef<HTMLDivElement>(null), triggerRef = useRef<HTMLButtonElement>(null);
  const menuId = useId(), theme = useDisplayTheme();
  const { ref: menuRef, displayed, leaving } = usePanePresence<HTMLDivElement>(open ? 'model' : null, menuId);
  useViewportBounds(menuRef, !!displayed);
  const selected = profiles.find(profile => profile.id === selectedProfileId);
  const effectiveEffort = selected?.thinking === 'disabled' ? null : reasoningEffortOverride ?? selected?.reasoningEffort ?? null;
  const candidate = profiles.find(profile => profile.id === (candidateId ?? selectedProfileId));
  const candidateEffort = candidate?.thinking === 'disabled' ? null
    : candidate?.id === selectedProfileId ? effectiveEffort : candidate?.reasoningEffort ?? null;
  const subagentsEnabled = subagents.settings?.enabled === true;
  const subagentLabel = t(language, subagentsEnabled ? 'settings.subagents.disable' : 'settings.subagents.enable');
  const subagentHelp = useSettingsHelp(open && !choosingModel
    ? `${subagentLabel} · ${t(language, 'settings.subagents.activation')}` : undefined, { compact: true });
  const selectedEfforts = connectedModelReasoningEfforts(selected, connections);
  const efforts = candidate === selected ? selectedEfforts : connectedModelReasoningEfforts(candidate, connections);
  // A live slider value belongs to this menu and model only. Keep the session
  // and plugin inputs on the saved value until the user releases the control.
  useLayoutEffect(() => { setPreviewEffort(null); }, [open, choosingModel, candidate?.id, controlStyle]);
  const preview = previewEffort && efforts.includes(previewEffort) ? previewEffort : null;
  const menuEffort = preview ?? candidateEffort;
  const shownEffort = candidate === selected ? menuEffort : effectiveEffort;
  const boosted = subagentsEnabled && confirmed && selected?.enabled && shownEffort === effectiveEffort
    && effectiveEffort === selectedEfforts.at(-1);
  const activeCandidate = confirmed && candidate?.id === selectedProfileId;
  const toggleSubagents = async () => {
    if (subagents.busy || !subagents.settings) return;
    setActionError(null);
    const enabled = !subagents.settings.enabled;
    try { await subagents.save({ enabled }); }
    catch (cause) {
      setActionError(cause instanceof Error ? cause.message : String(cause));
    }
  };
  const title = (selected?.name ?? selectedProfileId ?? (t(language, 'conversation.sessionModelSelector.chooseModel'))) + (selectedProfileId && !selected?.enabled ? ` · ${t(language, selected ? 'agent.profile.disabled' : 'agent.profile.missing')}` : '');
  const effortLabel = selected?.thinking === 'disabled'
    ? (t(language, 'conversation.sessionModelSelector.notApplicable'))
    : shownEffort ? t(language, `settings.llm.effort.${shownEffort}`) : selectedEfforts.length === 0 ? t(language, 'settings.llm.serviceDefault') : (t(language, 'conversation.sessionModelSelector.chooseLevel'));
  const close = () => { setOpen(false); returnFocusTo(triggerRef.current, interaction, menuRef.current); };
  useEffect(() => {
    const panel = menuRef.current;
    if (!open || !panel) return;
    focusOpenedPanel(panel, choosingModel
      ? panel.querySelector<HTMLElement>('button[aria-checked="true"]:not(:disabled)') ?? panel.querySelector<HTMLElement>('[role="menuitemradio"]:not(:disabled)')
      : panel.querySelector<HTMLElement>('.achbit-session-model__current'), interaction);
  }, [open, choosingModel, interaction]);
  useDismissibleLayer({ open, roots: [rootRef], trigger: triggerRef, onDismiss: () => setOpen(false) });
  const choose = async (effort: LlmReasoningEffort | null, profile = candidate) => {
    if (!profile?.enabled || busy) return;
    setActionError(null);
    try { await onSelect(profile.id, effort); }
    catch (cause) { setActionError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setCandidateId(null); }
  };
  return <div {...identity.part('root')} ref={rootRef} className="achbit-session-model">
    <ContextUsageControl language={language} contextUsage={contextUsage} contextCompositions={contextCompositions} retainedReading={retainedReading}
      contextOpen={contextOpen} setContextOpen={setContextOpen} rootRef={rootRef}
      onToggle={() => { setOpen(false); setContextOpen(value => !value); }} />
    <UiRegion slot="composer.model" input={{ kind: 'composer.model', profiles, connections, selectedProfileId,
      reasoningEffort: effectiveEffort, confirmed, busy, locale: language, theme }}
      debugActions={{ selectModel: { unavailableReason: busy ? 'model_settings_busy' : null } }}
      actions={{ selectModel: async (id, effort) => {
        if (busy) throw new Error('model_settings_busy');
        if (!profiles.some(profile => profile.id === id && profile.enabled)) throw new Error('model_profile_unavailable');
        await onSelect(id, effort);
      } }}>
      <button {...identity.action('trigger', 'click')} ref={triggerRef} type="button" className="achbit-session-model__selector" disabled={busy}
        aria-label={`${title} · ${effortLabel}`} aria-haspopup="dialog" aria-expanded={open} aria-controls={open ? menuId : undefined}
        onClick={() => {
          if (open) { setOpen(false); return; }
          setContextOpen(false); setCandidateId(null); setChoosingModel(false); setActionError(null);
          setOpen(true);
        }}>
        <span>{title}</span><span className="achbit-session-model__selector-effort" data-boosted={boosted || undefined}>{effortLabel}</span>
      </button>
      {displayed && <div {...identity.part('menu')} id={menuId} ref={menuRef} inert={leaving} aria-hidden={leaving || undefined}
        role="dialog" tabIndex={-1} className="achbit-session-model__menu" data-native-overlay
        aria-label={t(language, 'conversation.sessionModelSelector.modelAndReasoning')} onKeyDown={event => {
          if (event.key === 'Escape') {
            event.preventDefault(); event.stopPropagation();
            if (choosingModel) setChoosingModel(false); else close();
          }
          const role = (event.target as HTMLElement).getAttribute('role');
          const groupRole = ['menuitemradio', 'radio'].includes(role ?? '') ? role
            : event.target === event.currentTarget ? (choosingModel ? 'menuitemradio' : 'radio') : null;
          if (groupRole && ['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) {
            const buttons = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>(`button[role="${groupRole}"]:not(:disabled)`) ?? [])];
            if (!buttons.length) return;
            event.preventDefault();
            const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
            const next = nextEnabledIndex(buttons.map(() => true), index, event.key);
            buttons[next]?.focus();
          }
        }}>
        {choosingModel ? <>
          <button {...identity.action('back', 'click')} type="button" className="achbit-session-model__menu-back" onClick={() => setChoosingModel(false)}>
            <AchbitShellIcon name="chevronLeft" size={16} />{t(language, 'conversation.sessionModelSelector.chooseModel')}
          </button>
          <div className="achbit-session-model__model-list" role="menu" aria-label={t(language, 'conversation.sessionModelSelector.models')}>
          {connections.filter(connection => profiles.some(profile => profile.enabled && profile.connectionId === connection.id)).map(connection => <React.Fragment key={connection.id}>
            <div className="achbit-session-model__menu-title">{connection.name}</div>
            {profiles.filter(profile => profile.enabled && profile.connectionId === connection.id).map(profile => <button
              {...identity.action('select-profile', 'click', { profileId: profile.id })}
              key={profile.id} type="button" role="menuitemradio" aria-checked={candidate?.id === profile.id} aria-disabled={busy}
              onClick={() => {
                if (busy) return;
                setCandidateId(profile.id);
                setChoosingModel(false);
                const fixedEffort = connectedModelReasoningEfforts(profile, connections).length === 0;
                if (profile.id !== selectedProfileId && (profile.thinking === 'disabled' || fixedEffort || profile.reasoningEffort)) {
                  void choose(profile.thinking === 'disabled' || fixedEffort ? null : profile.reasoningEffort!, profile);
                }
              }}><span>{profile.name}</span>{candidate?.id === profile.id && <AchbitShellIcon name="check" />}</button>)}
          </React.Fragment>)}
          </div>
        </> : <>
          <div className="achbit-session-model__heading">
            <IconButton {...identity.action('subagents', 'click')} {...subagentHelp.helpEvents} icon="subagents" className="achbit-session-model__subagents" aria-label={subagentLabel}
              title="" aria-describedby={subagentHelp.helpId} aria-pressed={subagentsEnabled}
              disabled={subagents.busy && !subagents.saving} aria-disabled={subagents.busy} aria-busy={subagents.saving}
              onClick={() => void toggleSubagents()} />
            {subagentHelp.help}
            <button {...identity.action('models', 'click')} type="button" className="achbit-session-model__current" aria-haspopup="menu" onClick={() => setChoosingModel(true)}>
              <strong data-boosted={(boosted && activeCandidate) || undefined}>{candidate?.thinking === 'disabled' ? t(language, 'agent.profile.thinkingDisabled')
                : menuEffort ? t(language, `settings.llm.effort.${menuEffort}`) : efforts.length === 0 ? t(language, 'settings.llm.serviceDefault') : (t(language, 'conversation.sessionModelSelector.chooseLevel'))}</strong>
              <span><b>{candidate?.name ?? title}</b><AchbitShellIcon name="chevronRight" size={14} /></span>
            </button>
            <IconButton {...identity.action('settings', 'click')} icon="settings" className="achbit-session-model__settings"
              aria-label={t(language, 'settings.llm.openOverview')} disabled={!openModelSettings}
              onClick={() => {
                if (!openModelSettings) return;
                close();
                openModelSettings({ kind: 'overview' });
              }} />
          </div>
          {candidate?.thinking !== 'disabled' && efforts.length > 0 && controlStyle === 'slider' && <ReasoningEffortSlider
            key={candidate?.id} efforts={efforts} value={candidateEffort} disabled={busy || !candidate?.enabled}
            preview={preview} onPreview={setPreviewEffort}
            language={language} subagentsEnabled={subagentsEnabled && activeCandidate}
            onSelect={effort => choose(effort)} />}
          {candidate?.thinking !== 'disabled' && efforts.length > 0 && controlStyle === 'segments' && <SegmentedControl className="achbit-session-model__efforts" role="radiogroup"
            aria-label={t(language, 'settings.llm.reasoningEffort')}>
            {efforts.map(effort => <Button
              {...identity.action('select-effort', 'click', { profileId: candidate?.id, effort })}
              key={effort} role="radio" aria-checked={activeCandidate && effectiveEffort === effort}
              disabled={!candidate?.enabled} aria-disabled={busy || !candidate?.enabled} onClick={() => void choose(effort)}>{t(language, `settings.llm.effort.${effort}`)}</Button>)}
          </SegmentedControl>}
        </>}
        {(actionError || styleError) && <p className="achbit-session-model__error" role="alert">{actionError || styleError}</p>}
      </div>}
    </UiRegion>
  </div>;
}
