import { t } from '../../i18n';
import { useEffect, useState } from 'react';
import { interfaceReloadGuards, reloadInterface } from '../../services/interfaceReload';
import { useUiLanguage } from '../../useUiLanguage';
import { Button, ModalDialog, PanelHeader } from '../../ui-components';

export default function InterfaceReloadDialog() {
  const language = useUiLanguage();
  const [pending, setPending] = useState<ReturnType<typeof interfaceReloadGuards> | null>(null);
  const [error, setError] = useState('');
  const reload = () => { try { reloadInterface(); } catch (reason) { setError(String(reason)); } };
  useEffect(() => {
    const request = () => {
      const guards = interfaceReloadGuards();
      setError('');
      if (guards.length) setPending(guards); else reload();
    };
    window.addEventListener('achbit:request-interface-reload', request);
    return () => window.removeEventListener('achbit:request-interface-reload', request);
  }, []);
  if (!pending && !error) return null;
  const busy = pending?.some(guard => guard.busy);
  const close = () => { setPending(null); setError(''); };
  const title = t(language, 'conversation.interfaceReloadDialog.reloadInterface');
  return <ModalDialog className="achbit-gui-text-dialog-backdrop" aria-label={title} onClose={close}>
    <div className="achbit-gui-text-dialog">
      <PanelHeader><h2>{title}</h2></PanelHeader>
      <div className="achbit-gui-text-dialog__body">
        {pending && <>
          <p>{t(language, busy ? 'conversation.interfaceReloadDialog.savePending' : 'conversation.interfaceReloadDialog.unsavedSettings')}</p>
          <ul>{[...new Set(pending.map(guard => guard.label))].map(label => <li key={label}>{label}</li>)}</ul>
        </>}
        {error && <p role="alert">{error}</p>}
      </div>
      <footer>
        <Button autoFocus onClick={close}>{t(language, 'conversation.interfaceReloadDialog.back')}</Button>
        {!busy && <Button variant="danger" onClick={reload}>{t(language, 'conversation.interfaceReloadDialog.discardAndReload')}</Button>}
      </footer>
    </div>
  </ModalDialog>;
}
