import { t } from '../../i18n';
import { useEffect, useState } from 'react';
import { interfaceReloadGuards, reloadInterface } from '../../services/interfaceReload';
import { useUiLanguage } from '../../useUiLanguage';
import { ModalDialog } from '../../ui-components';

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
  return <ModalDialog className="achbit-gui-text-dialog-backdrop" aria-label={t(language, 'conversation.interfaceReloadDialog.reloadInterface')} onClose={() => { setPending(null); setError(''); }}>
    <div className="achbit-gui-text-dialog">
      <header><h2>{t(language, 'conversation.interfaceReloadDialog.reloadInterface')}</h2></header>
      <p>{busy ? (t(language, 'conversation.interfaceReloadDialog.savePending')) : (t(language, 'conversation.interfaceReloadDialog.unsavedSettings'))}</p>
      <ul>{[...new Set(pending?.map(guard => guard.label))].map(label => <li key={label}>{label}</li>)}</ul>
      {error && <p role="alert">{error}</p>}
      <footer><button onClick={() => { setPending(null); setError(''); }}>{t(language, 'conversation.interfaceReloadDialog.back')}</button>
        {!busy && <button onClick={reload}>{t(language, 'conversation.interfaceReloadDialog.discardAndReload')}</button>}</footer>
    </div>
  </ModalDialog>;
}
