import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import type { CollaborationRegistration, RegistrationReference, RegistrationRemovalReceipt } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { collaboration, readProjectAttempt } from '../../services/collaboration';
import { Button, ContextMenu, DisclosureSummary, IconButton, ModalDialog } from '../../ui-components';
import { projectText } from './projectView';
import { MemberHistoryPage } from './MemberHistoryPage';
import { AttemptActivityPages } from './AttemptActivity';
import {presentAssignment, failureSummary} from './attemptPresentation';
import './registrationRemoval.css';

export function RemovalReference({ item, language, onOpenTemplate }: {
  item: RegistrationReference; language: UiLanguage; onOpenTemplate?(id: string): void;
}) {
  const tr = projectText(language);
  const [reading, setReading] = useState(false);
  const fields = [['project', item.projectId], ['session', item.sessionId], ['template', item.templateId],
    ['task', item.taskId], [item.kind === 'attempt' ? 'attempt' : 'member', item.id]] as const;
  const path = [item.projectName, item.sessionName, item.templateName, item.name].filter(Boolean).join(' › ');
  return <details><DisclosureSummary><span><strong>{tr('removal.' + item.kind)}</strong> {path}</span></DisclosureSummary>
    <p>{tr('removal.handle.' + item.kind)}</p>
    <dl>{fields.map(([type, value]) => value && <div key={type}><dt>{tr('removal.id.' + type)}</dt><dd>{value}</dd></div>)}</dl>
    {item.templateId && onOpenTemplate && <Button size="compact" variant="secondary"
      onClick={() => onOpenTemplate(item.templateId!)}>{tr('removal.openTemplate')}</Button>}
    {item.kind === 'member' && item.projectId && item.sessionId && item.id && <>
      <Button size="compact" variant="secondary" onClick={() => setReading(true)}>{tr('memberHistory.title')}</Button>
      {reading && <ModalDialog className="achbit-gui-text-dialog-backdrop" aria-label={tr('memberHistory.title')} onClose={() => setReading(false)}>
        <div className="registration-removal-reader"><MemberHistoryPage language={language} active projectId={item.projectId}
          scopeSessionId={item.sessionId} memberId={item.id} back={() => setReading(false)} /></div>
      </ModalDialog>}
    </>}
    {item.kind === 'attempt' && item.projectId && item.taskId && item.id && <>
      <Button size="compact" variant="secondary" onClick={() => setReading(true)}>{tr('removal.openAttempt')}</Button>
      {reading && <RemovalAttempt language={language} projectId={item.projectId} taskId={item.taskId} attemptId={item.id} close={() => setReading(false)} />}
    </>}
  </details>;
}

function RemovalAttempt({ language, projectId, taskId, attemptId, close }: {
  language: UiLanguage; projectId: string; taskId: string; attemptId: string; close(): void;
}) {
  const tr = projectText(language);
  const [data, setData] = useState<Awaited<ReturnType<typeof readProjectAttempt>>>();
  const [error, setError] = useState('');
  useEffect(() => {
    const controller = new AbortController();
    void readProjectAttempt({projectId, taskId, attemptId}, controller.signal).then(value => {
      if (!controller.signal.aborted) setData(value);
    }).catch(cause => { if (!controller.signal.aborted) setError(String(cause)); });
    return () => controller.abort();
  }, [projectId, taskId, attemptId]);
  return <ModalDialog className="achbit-gui-text-dialog-backdrop" aria-label={tr('removal.openAttempt')} onClose={close}>
    <section className="achbit-gui-text-dialog registration-removal-attempt">
      <header><h2>{data ? presentAssignment(data.task,language).heading : tr('removal.openAttempt')}</h2><Button onClick={close}>{tr('close')}</Button></header>
      {error ? <CollaborationErrorNotice language={language} error={error}/> : data ? <><p>{tr(data.attempt.status)}</p>
        <AttemptActivityPages target={{projectId, taskId, attemptId}} latest={data} status={data.attempt.status} language={language} active deliveryItemId={data.attempt.deliveryItemId} />
        {data.attempt.result && (data.attempt.status==='failed' ? <CollaborationErrorNotice language={language} error={data.attempt.result} summary={failureSummary(data.attempt.result,language)}/> : <p>{data.attempt.result}</p>)}</> : <p role="status">{tr('loading')}</p>}
    </section>
  </ModalDialog>;
}

export function RegistrationRemoval({ entry, language, onRemoved, onRefresh, onOpenTemplate }: {
  entry: CollaborationRegistration; language: UiLanguage; onRemoved(): void; onRefresh?(): void; onOpenTemplate?(id: string): void;
}) {
  const tr = projectText(language);
  const trigger = useRef<HTMLButtonElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const refreshOnDismiss = useRef(false);
  const menuId = useId();
  const [menu, setMenu] = useState<{x: number; y: number} | null>(null);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [receipt, setReceipt] = useState<RegistrationRemovalReceipt | null>(null);
  const [error, setError] = useState('');
  const [refresh, setRefresh] = useState(0);
  useLayoutEffect(() => { if (open) cancel.current?.focus({ preventScroll: true }); }, [open]);
  useEffect(() => {
    if (!open) return;
    const controller = new AbortController();
    setReceipt(null); setError('');
    void collaboration.previewRemoval(entry, controller.signal).then(result => {
      if (!controller.signal.aborted) setReceipt(result);
    }).catch(cause => { if (!controller.signal.aborted) setError(String(cause)); });
    return () => controller.abort();
  }, [entry, open, refresh]);
  if (entry.id === 'native' || entry.kind === 'native') return null;
  const actions = tr('removal.actions', { name: entry.name });
  const title = tr('removal.title', { name: entry.name });
  const openMenu = () => {
    const box = trigger.current?.getBoundingClientRect();
    if (box) setMenu({ x: box.right, y: box.bottom + 4 });
  };
  const close = () => {
    if (busy) return;
    setOpen(false); trigger.current?.focus();
    if (refreshOnDismiss.current) { refreshOnDismiss.current = false; onRefresh?.(); }
  };
  const submit = async () => {
    if (busy || receipt?.status !== 'ready') return;
    setBusy(true); setError('');
    try {
      const result = await collaboration.removeRegistration(entry, receipt.instanceId);
      if (result.status === 'removed') { setOpen(false); onRemoved(); }
      else setReceipt(result);
    } catch (cause) { refreshOnDismiss.current = true; setError(String(cause)); } finally { setBusy(false); }
  };
  return <>
    <IconButton ref={trigger} icon="more" size="compact" aria-label={actions} title={actions}
      aria-haspopup="menu" aria-expanded={!!menu} aria-controls={menu ? menuId : undefined}
      onClick={() => menu ? setMenu(null) : openMenu()}
      onKeyDown={e => { if (e.key === 'ArrowDown') { e.preventDefault(); openMenu(); } }} />
    {menu && <ContextMenu {...menu} id={menuId} label={actions} align="end" anchor={trigger}
      className="achbit-gui-session-context-menu" onClose={reason => { setMenu(null); if (reason === 'escape') trigger.current?.focus(); }}>
      <Button role="menuitem" onClick={() => { setMenu(null); setReceipt(null); setError(''); setOpen(true); }}>{tr('removal.action')}</Button>
    </ContextMenu>}
    {open && <ModalDialog className="achbit-gui-text-dialog-backdrop" aria-label={title} busy={busy} onClose={close}>
      <section className="achbit-gui-text-dialog">
        <header><h2>{title}</h2></header>
        <p className="achbit-gui-text-dialog__message">{tr('removal.scope')}</p>
        {receipt?.status === 'blocked' && <>
          <p>{tr('removal.inUse')}</p>
          <div className="registration-removal-references">{receipt.references.map((item, index) =>
            <RemovalReference key={index} item={item} language={language} onOpenTemplate={onOpenTemplate} />)}</div>
        </>}
        {error && <CollaborationErrorNotice language={language} error={error}/>}
        {!receipt && !error && <p role="status">{tr('removal.checking')}</p>}
        <footer><Button ref={cancel} disabled={busy} onClick={close}>{tr('cancel')}</Button>
          {receipt?.status === 'blocked' || (!receipt && error)
            ? <Button onClick={() => setRefresh(value => value + 1)}>{tr('removal.refresh')}</Button>
            : <Button variant="danger" disabled={busy || receipt?.status !== 'ready'} onClick={() => void submit()}>{tr('removal.action')}</Button>}
        </footer>
      </section>
    </ModalDialog>}
  </>;
}
