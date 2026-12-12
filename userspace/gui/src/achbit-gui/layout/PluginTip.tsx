import { useEffect, useId, useRef, useState, type RefObject } from 'react';
import { returnFocusTo, useInteractionFocus } from '../../components/shared/interactionFocus';
import { useDismissibleLayer } from '../../components/shared/useDismissibleLayer';
import { t, type UiLanguage } from '../../i18n';
import { pluginTipReceipt, useReleasePrompts } from '../../components/shared/releasePrompts';
import { useSettingsStore } from '../../state/settingsStore';
import { Button, CloseButton, PanelHeader, UiIcon, UI_ICON_ROLES } from '../../ui-components';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import './pluginTip.css';

let presented = false;

/** Only the first visible workbench presents this tip. No plugin preference or session changes. */
export function PluginTip({ language, anchor, onManage }: {
  language: UiLanguage;
  anchor: RefObject<HTMLButtonElement | null>;
  onManage(opener: HTMLButtonElement): void;
}) {
  const identity = useUiOwner('navigation.plugin-tip');
  const interaction = useInteractionFocus();
  const heading = useId();
  const tip = useRef<HTMLElement>(null);
  const entered = useRef(false);
  const [open, setOpen] = useState(false);
  const { pluginTip } = useReleasePrompts(language);
  const settingsReady = useSettingsStore(state => state.storePath !== null);

  useEffect(() => {
    if (presented || !settingsReady || pluginTip !== 'available') return;
    const present = () => {
      if (document.visibilityState !== 'visible') return;
      document.removeEventListener('visibilitychange', present);
      try {
        if (localStorage.getItem(pluginTipReceipt)) { presented = true; return; }
      } catch (error) { console.error('Cannot read the plugin tip receipt.', error); }
      if (!anchor.current?.getClientRects().length || document.querySelector('dialog[open]')) return;
      presented = true;
      setOpen(true);
    };
    document.addEventListener('visibilitychange', present);
    present();
    return () => document.removeEventListener('visibilitychange', present);
  }, [anchor, settingsReady, pluginTip]);

  useEffect(() => {
    if (open) {
      try {
        localStorage.setItem(pluginTipReceipt, '1');
      } catch (error) { console.error('Cannot remember the plugin tip.', error); }
    }
  }, [open]);

  useDismissibleLayer({ open, roots: [tip], trigger: anchor, onDismiss(reason) {
    // Initial focus stays in the workbench. Tab must be able to reach the tip first.
    if (reason !== 'focus-outside' || entered.current) setOpen(false);
  } });
  if (!open) return null;
  return <aside {...identity.part('notice')} ref={tip} className="plugin-tip" aria-labelledby={heading}
    data-native-overlay onFocusCapture={() => { entered.current = true; }}>
    <PanelHeader>
      <h2 id={heading}><UiIcon name={UI_ICON_ROLES.settings.plugins} size={17} />{t(language, 'achbitGui.pluginTip.title')}</h2>
      <CloseButton {...identity.action('dismiss', 'click')} size="compact" aria-label={t(language, 'achbitGui.pluginTip.dismiss')}
        onClick={() => { setOpen(false); returnFocusTo(anchor.current, interaction, tip.current); }} />
    </PanelHeader>
    <p role="status">{t(language, 'achbitGui.pluginTip.body', {
      path: t(language, 'achbitGui.settings.entry') + '\u00a0→\u00a0' + t(language, 'settings.nav.plugins'),
    })}</p>
    <Button {...identity.action('manage', 'click')} size="compact" className="plugin-tip__manage"
      onClick={() => { if (anchor.current) onManage(anchor.current); }}>
      {t(language, 'achbitGui.pluginTip.manage')}<UiIcon name="chevronRight" size={13} />
    </Button>
  </aside>;
}
