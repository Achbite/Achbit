import { useCallback, useEffect, useRef, useState } from 'react';
import { interfaceReloadGuards } from '../../services/interfaceReload';
import { Button, ModalDialog } from '../../ui-components';
import { t, type UiLanguage } from '../../i18n';

/** Closing settings or leaving via history consults the editors that own the drafts. */
export function useSettingsDeparture(open: boolean, language: UiLanguage) {
  const [guards, setGuards] = useState<ReturnType<typeof interfaceReloadGuards> | null>(null);
  const reply = useRef<((allow: boolean) => void) | null>(null);
  const request = useCallback((): Promise<boolean> => {
    if (reply.current) return Promise.resolve(false);
    const dirty = open ? interfaceReloadGuards() : [];
    if (!dirty.length) return Promise.resolve(true);
    setGuards(dirty);
    return new Promise(resolve => { reply.current = resolve; });
  }, [open]);
  useEffect(() => () => { reply.current?.(false); reply.current = null; }, []);
  const finish = (allow: boolean) => {
    if (allow) {
      const latest = interfaceReloadGuards();
      if (latest.some(item => item.busy)) { setGuards(latest); return; }
    }
    const resolve = reply.current;
    reply.current = null; setGuards(null); resolve?.(allow);
  };
  const busy = guards?.some(item => item.busy);
  const title = t(language, 'achbitGui.settings.leave');
  const dialog = guards && <ModalDialog aria-label={title} className="achbit-gui-text-dialog-backdrop" onClose={() => finish(false)}>
    <div className="achbit-gui-text-dialog"><h2>{title}</h2>
      <p>{t(language, busy ? 'achbitGui.settings.saving' : 'achbitGui.settings.unsaved')}</p>
      <ul>{[...new Set(guards.map(item => item.label))].map(label => <li key={label}>{label}</li>)}</ul>
      <footer><Button autoFocus onClick={() => finish(false)}>{t(language, 'app.closeConfirm.cancel')}</Button>
        {!busy && <Button variant="danger" onClick={() => finish(true)}>{t(language, 'achbitGui.settings.discard')}</Button>}</footer>
    </div>
  </ModalDialog>;
  return { request, dialog };
}
