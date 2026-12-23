import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useRef, useState } from 'react';
import { Button, CloseButton, PanelHeader, IconButton, DisclosureSummary, ModalDialog } from '../../ui-components';
import { t, type UiLanguage } from '../../i18n';
import useAppStatusStore from '../../state/appStatusStore';
import { isRemoteHost, remoteHostLabel } from '../../services/hostTarget';
import { connectSsh, getSshTarget, openLocalWindow } from '../../services/runtimeAdapter';
import './sshConnection.css';

export default function SshConnection({ language }: { language: UiLanguage }) {
  const apiStatus = useAppStatusStore(state => state.apiStatus);
  const remote = isRemoteHost();
  const connected = remote && apiStatus === 'connected';
  const identity = useUiOwner('connection.ssh');
  const [open, setOpen] = useState(false), [busy, setBusy] = useState(false), [error, setError] = useState('');
  const [destination, setDestination] = useState(''), [port, setPort] = useState('');
  const [username, setUsername] = useState('');
  const [remoteShell, setRemoteShell] = useState<'posix' | 'windows'>('posix');
  const [cliPath, setCliPath] = useState('achbit-cli'), [userRoot, setUserRoot] = useState('');
  const [identityFile, setIdentityFile] = useState(''), [configFile, setConfigFile] = useState('');
  const text = (key: string) => t(language, `achbitGui.ssh.${key}`);
  const connectionLabel = remote ? `SSH · ${t(language, `achbitGui.status.${apiStatus}`)}` : text('connect');
  // A late target lookup must not overwrite edits or a reopened form.
  const lookup = useRef(0);
  const hostField = useRef<HTMLInputElement>(null);
  const close = () => { lookup.current++; setOpen(false); };
  const showConnection = () => {
    const revision = ++lookup.current;
    setOpen(true); setError('');
    void getSshTarget().then(target => {
      if (!target || revision !== lookup.current) return;
      const separator = target.destination.lastIndexOf('@');
      setUsername(separator >= 0 ? target.destination.slice(0, separator) : '');
      setDestination(separator >= 0 ? target.destination.slice(separator + 1) : target.destination);
      setPort(target.port?.toString() ?? '');
      setCliPath(target.cliPath); setUserRoot(target.userRoot ?? '');
      setRemoteShell(target.remoteShell ?? 'posix');
      setIdentityFile(target.identityFile ?? ''); setConfigFile(target.configFile ?? '');
    }).catch(reason => { if (lookup.current === revision) setError(String(reason)); });
  };
  return <>
    <IconButton icon="link" {...identity.action('open', 'click')} className="reader-icon-button ssh-connection-button" data-connected={connected} title={connectionLabel}
      aria-label={remote ? `${connectionLabel} · ${text('details')}` : connectionLabel} aria-haspopup="dialog" aria-expanded={open} onClick={showConnection} />
    {open && <ModalDialog initialFocusRef={hostField} className="achbit-gui-text-dialog-backdrop" aria-label={text('connect')} busy={busy} onClose={close}>
      <form onChangeCapture={() => { lookup.current++; }} className="ssh-connection-dialog" onSubmit={event => {
        event.preventDefault(); lookup.current++; setBusy(true); setError('');
        void connectSsh({ destination: username.trim() ? `${username.trim()}@${destination.trim()}` : destination.trim(), port: port ? Number(port) : undefined,
          cliPath: cliPath.trim(), userRoot: userRoot.trim() || undefined, remoteShell,
          identityFile: identityFile.trim() || undefined, configFile: configFile.trim() || undefined })
          .then(close).catch(reason => setError(String(reason))).finally(() => setBusy(false));
      }}>
        <PanelHeader><h2>{isRemoteHost() ? text('details') : text('connect')}</h2>
          <CloseButton aria-label={t(language,'window.close')} disabled={busy} onClick={close}/>
        </PanelHeader>
        <div className="ssh-connection-fields">
          {isRemoteHost() && <p>{remoteHostLabel()}</p>}
          <label>{text('destination')}<input ref={hostField} required value={destination} onChange={e => setDestination(e.target.value)} placeholder="user@host" /></label>
          <label>{text('port')}<input type="number" min="1" max="65535" value={port} onChange={e => setPort(e.target.value)} placeholder="22" /></label>
          <label>{text('username')}<input value={username} onChange={e => setUsername(e.target.value)} autoComplete="username" /></label>
          <label>{text('remoteShell')}<select value={remoteShell} onChange={e => setRemoteShell(e.target.value as 'posix' | 'windows')}>
            <option value="posix">macOS / Linux</option><option value="windows">Windows (OpenSSH)</option>
          </select></label>
          <label>{text('cliPath')}<input required value={cliPath} onChange={e => setCliPath(e.target.value)} /></label>
          <details><DisclosureSummary>{text('advanced')}</DisclosureSummary>
            <label>{text('identityFile')}<input value={identityFile} onChange={e => setIdentityFile(e.target.value)} /></label>
            <label>{text('configFile')}<input value={configFile} onChange={e => setConfigFile(e.target.value)} /></label>
            <label>{text('userRoot')}<input value={userRoot} onChange={e => setUserRoot(e.target.value)} /></label>
          </details>
          <p>{text('authentication')}</p>
          {error && <p role="alert">{error}</p>}
        </div>
        <footer><Button disabled={busy} onClick={() => {
          setBusy(true); void openLocalWindow().then(close).catch(reason => setError(String(reason))).finally(() => setBusy(false));
        }}>{text('newLocal')}</Button><Button disabled={busy} onClick={close}>{text('cancel')}</Button><Button type="submit" variant="primary" disabled={busy}>{text('connect')}</Button></footer>
      </form>
    </ModalDialog>}
  </>;
}
