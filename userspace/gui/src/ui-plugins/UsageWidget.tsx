import { useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { ConversationReaderLayout } from '../components/local-agent/LocalAgentPanel';
import { useLocalAgentStore } from '../state/localAgentStore';
import { useSettingsStore } from '../state/settingsStore';
import { UiPluginSlotView, useDisplayTheme } from './UiPlugins';
import { normalizeUiLanguage } from '../i18n';
import { usageWidgetLabels } from './usageWidgetLabels';
import { useUsageCostDisplay } from './usageCost';
import type { UiPluginInput } from './types';

/** Every provider response advances these counters, so the widget reconciles usage after each one. */
export function usageRevision(history: ReadonlyArray<{ providerCallCount: number; inputTokens: number; outputTokens: number }> | undefined) {
  return (history ?? []).reduce((total, run) => total + run.providerCallCount + run.inputTokens + run.outputTokens, 0);
}

// The summary needs 182px plus the 16px inset and an 8px gap to the input.
export function usageWidgetLayout(
  pane: Pick<DOMRect, 'right' | 'height'>,
  composer?: Pick<DOMRect, 'right' | 'height' | 'top'>,
  accessories?: Pick<DOMRect, 'top' | 'height'>,
) {
  const room = composer?.height ? pane.right - composer.right - 24 : Infinity;
  const compact = room < 182;
  // The jump button normally floats above the editor. Decision cards already
  // include the accessory row in the editor's height.
  const overhang = composer && accessories?.height ? Math.max(0, composer.top - accessories.top) : 0;
  return {
    compact,
    height: compact && composer ? Math.max(0, pane.height - composer.height - overhang - 8) : pane.height,
    summaryWidth: compact ? 320 : Math.min(320, Math.floor(room)),
  };
}

export function UsageWidget({ readerLayout, hidden, onSettings }: {
  readerLayout: ConversationReaderLayout;
  hidden: boolean;
  onSettings(): void;
}) {
  const enabled = useSettingsStore(state => state.effectiveSettings['gui.usageWidget.enabled']) !== false;
  const visibility = useSettingsStore(state => state.effectiveSettings['gui.usageWidget.visibility']);
  const locale = normalizeUiLanguage(useSettingsStore(state => state.effectiveSettings['workbench.language']));
  const profile = useLocalAgentStore(state => state.profiles.find(profile => profile.id === state.selectedProfileId));
  const connection = useLocalAgentStore(state => state.connections.find(connection => connection.id === profile?.connectionId)) ?? null;
  const revision = useLocalAgentStore(state => usageRevision(state.projection?.tokenUsageHistory));
  const patch = useSettingsStore(state => state.patchUserSetting);
  const [expanded, setExpanded] = useState(false);
  const [compact, setCompact] = useState(false);
  const [dockVisibility, setDockVisibility] = useState<'summary' | 'collapsed'>('collapsed');
  const boundary = useRef<HTMLDivElement>(null);
  const theme = useDisplayTheme();
  const costDisplay = useUsageCostDisplay();
  useLayoutEffect(() => {
    setDockVisibility('collapsed');
    setExpanded(false);
  }, [readerLayout.visible, compact]);
  useLayoutEffect(() => {
    const element = boundary.current;
    const page = element?.parentElement;
    if (!element || !page) return;
    const target = readerLayout.visible ? readerLayout.conversationBounds : page;
    if (!target) return;
    const surface = readerLayout.conversationBounds?.parentElement ?? page;
    const composer = surface.querySelector<HTMLElement>('.local-agent--workbench .local-agent__composer-shell');
    const dock = composer?.querySelector('.conversation-change-dock');
    const align = () => {
      const pageRect = page.getBoundingClientRect();
      const rect = target.getBoundingClientRect();
      const fit = usageWidgetLayout(rect, composer?.getBoundingClientRect(), dock?.getBoundingClientRect());
      setCompact(fit.compact);
      element.style.setProperty('--ac-usage-summary-room', fit.summaryWidth + 'px');
      Object.assign(element.style, {
        left: `${rect.left - pageRect.left}px`, top: `${rect.top - pageRect.top}px`,
        width: `${rect.width}px`, height: `${fit.height}px`,
      });
    };
    align();
    const observer = new ResizeObserver(align);
    observer.observe(page);
    if (composer) observer.observe(composer);
    // A moving pet can translate the dock without resizing it.
    const movement = new MutationObserver(align);
    if (dock) {
      observer.observe(dock);
      movement.observe(dock, { attributes: true, attributeFilter: ['style'] });
    }
    if (target !== page) observer.observe(target);
    return () => { observer.disconnect(); movement.disconnect(); };
  }, [enabled, hidden, readerLayout.visible, readerLayout.conversationBounds]);
  const temporaryDock = readerLayout.visible || compact;
  const concealed = hidden || (readerLayout.visible && readerLayout.expanded);
  const displayVisibility = concealed || visibility === 'hidden' ? 'hidden'
    : temporaryDock ? dockVisibility : visibility === 'collapsed' ? 'collapsed' : 'summary';
  // Conversation text streams independently of usage. Do not redraw the plugin for every token.
  const input = useMemo<UiPluginInput>(() => ({ kind: 'usage.widget', connection, modelId: profile?.model ?? null,
    visibility: displayVisibility, expanded, revision, locale, theme,
    costDisplay: { currency: costDisplay.currency, usdRate: costDisplay.usdRate }, labels: usageWidgetLabels(locale) }),
  [connection, profile?.model, displayVisibility, expanded, revision, locale, theme, costDisplay.currency, costDisplay.usdRate]);
  if (!enabled) return null;
  return <div ref={boundary} className="achbit-gui-usage-boundary" hidden={concealed}>
    <UiPluginSlotView slot="usage.widget" input={input}
      actions={{ setExpanded, setUsageVisibility: value => {
        if (value !== 'summary') setExpanded(false);
        // A narrow pane or the Reader temporarily overrides the saved preference.
        if (temporaryDock && value !== 'hidden') setDockVisibility(value);
        else void patch('gui.usageWidget.visibility', value);
      }, openUsageSettings: onSettings }}>{null}</UiPluginSlotView>
  </div>;
}
