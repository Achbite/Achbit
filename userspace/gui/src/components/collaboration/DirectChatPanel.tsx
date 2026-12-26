import { Fragment, useEffect, useRef, useState, type RefObject } from 'react';
import type { ConversationProject } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { directChat, isDirectChatRegistration, type DirectChatSession, type DirectChatHistory } from '../../services/directChat';
import { useInterfaceReloadGuard } from '../../services/interfaceReload';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { Button, CloseButton, IconButton, ModalDialog, NativeSelect, PanelHeader } from '../../ui-components';
import { AgentReaderBody } from '../local-agent/AgentReaderBody';
import { readComposerDraft, saveComposerDraft } from '../local-agent/composerDraftStorage';
import { emptyComposerState } from '../local-agent/composerSubmission';
import { submitReplyOnEnter } from '../local-agent/replyKeyboard';
import { CollaborationErrorNotice } from './CollaborationErrorNotice';
import { ReadingMessage } from './MemberReadingRows';
import { useRegistrations } from './useRegistrations';
import { useDirectHistory } from './directHistory';
import '../local-agent/agentTasksPanel.css';
import './projectPanel.css';
import './directChat.css';

type Controls = { language: UiLanguage; busy: boolean; setBusy(busy: boolean): void; owner: ReturnType<typeof useUiOwner> };

function chatLabel(item: DirectChatSession) {
  return item.title === item.name ? item.title : item.title + ' · ' + item.name;
}

export function DirectChatPanel({ project, language, close, returnFocusRef }: {
  project: ConversationProject; language: UiLanguage; close(): void; returnFocusRef: RefObject<HTMLElement | null>;
}) {
  const [sessions, setSessions] = useState<DirectChatSession[]>();
  const [selected, setSelected] = useState('');
  const owner = useUiOwner('collaboration.direct-chat', undefined, { projectId: project.id, sessionId: selected || undefined });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  const session = sessions?.find(item => item.sessionId === selected);
  const labels = new Map<string, number>();
  for (const item of sessions ?? []) {
    const name = chatLabel(item);
    labels.set(name, (labels.get(name) ?? 0) + 1);
  }
  const label = t(language, 'collaboration.directChat.title');
  useInterfaceReloadGuard(false, label, busy);
  useEffect(() => {
    const controller = new AbortController();
    setError('');
    void directChat.list(project.id, controller.signal).then(list => {
      if (controller.signal.aborted) return;
      setSessions(list);
      setSelected(list[0]?.sessionId ?? '');
    }).catch(cause => { if (!controller.signal.aborted) setError(String(cause)); });
    return () => controller.abort();
  }, [project.id, retry]);

  return <ModalDialog className="achbit-gui-text-dialog-backdrop" aria-labelledby="direct-chat-title" busy={busy}
    onClose={close} returnFocusRef={returnFocusRef}>
    <section className="direct-chat" {...owner.part('panel')}>
      <PanelHeader><h2 id="direct-chat-title">{label} · {project.title}</h2>
        <CloseButton aria-label={t(language, 'collaboration.close')} disabled={busy} onClick={close}/></PanelHeader>
      {error ? <CollaborationErrorNotice language={language} error={error} onRetry={() => setRetry(n => n + 1)}/>
        : !sessions ? <p role="status">{t(language, 'collaboration.loading')}</p> : <>
          {sessions.length > 0 && <NativeSelect {...owner.action('session', 'select')} value={selected} disabled={busy}
            aria-label={t(language, 'collaboration.directChat.session')} onChange={event => setSelected(event.target.value)}>
            {sessions.map(item => <option key={item.sessionId} value={item.sessionId}>
              {chatLabel(item)}{labels.get(chatLabel(item)) === 1 ? '' : ' · ' + item.sessionId.slice(-6)}
            </option>)}
            <option value="">{t(language, 'collaboration.directChat.new')}</option>
          </NativeSelect>}
          {session ? <DirectConversation key={session.sessionId} session={session} owner={owner} language={language} busy={busy} setBusy={setBusy}/>
            : <CreateDirectChat key={project.workspaceBindings[0]?.workspaceId} project={project} language={language}
              owner={owner} busy={busy} setBusy={setBusy} created={item => {
                setSessions([item, ...sessions.filter(other => other.sessionId !== item.sessionId)]);
                setSelected(item.sessionId);
              }}/>}
        </>}
    </section>
  </ModalDialog>;
}

function CreateDirectChat({ project, created, language, busy, setBusy, owner }: Controls & {
  project: ConversationProject; created(item: DirectChatSession): void;
}) {
  const workspace = project.workspaceBindings[0];
  const registry = useRegistrations(!!workspace);
  const programs = registry.entries.filter(isDirectChatRegistration);
  const [registrationId, setRegistrationId] = useState('');
  const [title, setTitle] = useState('');
  const [confirmed, setConfirmed] = useState(false);
  const [error, setError] = useState('');
  const request = useRef<{ key: string; id: string } | null>(null);
  const program = programs.find(entry => entry.id === registrationId);
  if (!workspace) return <p role="status">{t(language, 'collaboration.directChat.noWorkspace')}</p>;
  if (registry.error) return <CollaborationErrorNotice language={language} error={registry.error} onRetry={registry.refresh}/>;
  if (!registry.loaded) return <p role="status">{t(language, 'collaboration.loading')}</p>;
  if (!programs.length) return <p role="status">{t(language, 'collaboration.directChat.noProgram')}</p>;

  async function create() {
    if (!program || !confirmed || busy) return;
    setBusy(true);
    setError('');
    const key = JSON.stringify([registrationId, title.trim()]);
    if (request.current?.key !== key) request.current = { key, id: crypto.randomUUID() };
    try {
      created(await directChat.create({ projectId: project.id, registrationId, requestId: request.current.id,
        nativeSandbox: 'none', ...(title.trim() ? { title: title.trim() } : {}) }));
    } catch (cause) { setError(String(cause)); }
    finally { setBusy(false); }
  }

  return <form className="direct-chat__create" onSubmit={event => { event.preventDefault(); void create(); }}>
    <label>{t(language, 'collaboration.directChat.program')}
      <NativeSelect {...owner.action('program', 'select')} value={registrationId} disabled={busy} onChange={event => {
        setRegistrationId(event.target.value); setConfirmed(false); setError('');
      }}>
        <option value="">{t(language, 'collaboration.directChat.choose')}</option>
        {programs.map(item => <option key={item.id} value={item.id}>{item.name} · {item.id}</option>)}
      </NativeSelect>
    </label>
    <label>{t(language, 'collaboration.directChat.optionalTitle')}
      <input type="text" disabled={busy} value={title} placeholder={program?.name} onChange={event => setTitle(event.target.value)}/>
    </label>
    <p>{t(language, 'collaboration.directChat.isolation', { workspace: workspace.displayName })}</p>
    <label className="direct-chat__confirm"><input {...owner.action('confirm', 'click')} type="checkbox"
      checked={confirmed} disabled={!program || busy} onChange={event => setConfirmed(event.target.checked)}/>
      {t(language, 'collaboration.directChat.confirm')}</label>
    {error && <CollaborationErrorNotice language={language} error={error}/>}
    <Button {...owner.action('create', 'click', { registrationId })} type="submit" variant="primary" disabled={!program || !confirmed || busy}>
      {t(language, 'collaboration.directChat.create')}</Button>
  </form>;
}

export function DirectChatTranscript({ history, language, earlier, busy }: {
  history: DirectChatHistory; language: UiLanguage; earlier(): void; busy: boolean;
}) {
  return <div className="member-message-flow">
    {history.hasEarlier && <Button disabled={busy} onClick={earlier}>{t(language, 'collaboration.directChat.earlier')}</Button>}
    {history.turns.map(turn => <Fragment key={turn.turnId}>
      <ReadingMessage author="human" name={t(language, 'agent.history.user')} source="user" text={turn.text} itemId={turn.turnId + ':user'}/>
      {turn.answer && <ReadingMessage author="assistant" name={history.name} text={turn.answer} itemId={turn.turnId + ':reply'}/>}
      {(turn.status !== 'completed' || !turn.answer) && <p role="status" data-turn-status={turn.status}>
        {t(language, 'collaboration.directChat.' + turn.status)}</p>}
      {turn.released === false && <p role="alert">{t(language, 'collaboration.directChat.release')}</p>}
      {turn.error && !(turn.status === 'cancelled' && turn.error === 'external_agent_cancelled')
        && <CollaborationErrorNotice language={language} error={turn.error} announce={false}/>}
    </Fragment>)}
    {!history.turns.length && <p>{t(language, 'collaboration.directChat.empty', { name: history.name })}</p>}
  </div>;
}

function DirectConversation({ session, language, busy, setBusy, owner }: Controls & { session: DirectChatSession }) {
  const { sessionId } = session;
  const { history, running, reading, read, error } = useDirectHistory(session);
  const draftKey = 'direct:' + sessionId;
  const [draft, setDraft] = useState(() => readComposerDraft(draftKey));
  const [failure, setFailure] = useState('');
  const stopRequest = useRef<{ turnId: string; requestId: string } | null>(null);
  function edit(text: string, submissionId?: string) {
    const next = { ...emptyComposerState(), draft: text, submissionId };
    setDraft(next);
    saveComposerDraft(draftKey, next);
  }
  // A lost reply can be reconciled by reading the original turn, without a second send.
  useEffect(() => {
    if (draft.submissionId && history?.turns.some(turn => turn.requestId === draft.submissionId && turn.text === draft.draft)) {
      edit('');
      setFailure('');
    }
  }, [history, draft]);

  const canSend = !!history && !running && !error && !busy && !!draft.draft.trim();
  async function submit(stop: boolean) {
    if (stop ? busy || running?.status !== 'running' : !canSend) return;
    setBusy(true);
    setFailure('');
    try {
      if (stop && running) {
        if (stopRequest.current?.turnId !== running.turnId) {
          stopRequest.current = { turnId: running.turnId, requestId: crypto.randomUUID() };
        }
        await directChat.stop({ sessionId, ...stopRequest.current });
      } else {
        const requestId = draft.submissionId ?? crypto.randomUUID();
        edit(draft.draft, requestId);
        await directChat.send({ sessionId, text: draft.draft, requestId });
        edit('');
      }
    } catch (cause) { setFailure(String(cause)); }
    finally { await read(); setBusy(false); }
  }

  return <>
    <div className="direct-chat__reader">
      <AgentReaderBody viewKey={draftKey} active ready={!!history} addressed={false} language={language}>
        {history ? <DirectChatTranscript history={history} language={language} busy={busy || reading}
          earlier={() => void read(history.turns[0].turnId)}/>
          : !error && <p role="status">{t(language, 'agent.team.loading')}</p>}
      </AgentReaderBody>
    </div>
    {(error || failure) && <CollaborationErrorNotice language={language} error={error || failure}/>}
    <form className="direct-chat__composer" onSubmit={event => { event.preventDefault(); void submit(false); }}>
      <textarea {...owner.action('input', 'type')} aria-label={t(language, 'collaboration.directChat.input', { name: session.name })}
        placeholder={t(language, 'collaboration.directChat.input', { name: session.name })} rows={2} readOnly={busy}
        value={draft.draft} onChange={event => edit(event.target.value)} onKeyDown={submitReplyOnEnter}/>
      <div>
        <span>{t(language, 'collaboration.directChat.oneShot')}</span>
        <IconButton {...owner.action('refresh', 'click')} icon="refresh" disabled={busy || reading}
          aria-label={t(language, 'agent.team.refresh')} onClick={() => void read()}/>
        {running ? <Button {...owner.action('stop', 'click', { turnId: running.turnId })} variant="outline"
          disabled={busy || running.status === 'stopping'} onClick={() => void submit(true)}>{t(language, 'agent.composer.stop')}</Button>
          : <Button {...owner.action('send', 'click')} variant="primary" type="submit" disabled={!canSend}
            title={t(language, 'agent.composer.sendEnter')}>{t(language, 'agent.composer.send')}</Button>}
      </div>
    </form>
  </>;
}
