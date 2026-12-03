import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import type { CollaborationAttempt, CollaborationMemberHistory, CollaborationTask, SessionProjection } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, DisclosureSummary, IconButton, UiIcon } from '../../ui-components';
import { isAttemptActive, projectAttemptReader, readMemberHistory, type readProjectAttempt, type MemberHistoryTarget } from '../../services/collaboration';
import { ReadingMarkdown } from '../local-agent/BufferedMarkdown';
import { AttemptActivityPages } from './AttemptActivity';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { SessionRunStatus } from '../local-agent/SessionRunStatus';
import { AgentConversationHistory } from '../local-agent/AgentTasksPanel';
import { projectText, taskHeading } from './projectView';

type FocusAttempt = { taskId: string; attemptId: string };
type AttemptControls = (task: CollaborationTask, attempt: CollaborationAttempt) => ReactNode;
type ReaderProps = MemberHistoryTarget & {
  language: UiLanguage; active: boolean; back(): void; focusAttempt?: FocusAttempt; renderAttemptControls?: AttemptControls;
};

/** A member Reader fetches only this conversation's authorized assignments, even when restored directly. */
export function MemberHistoryPage({ projectId, scopeSessionId, memberId, language, active, back, focusAttempt, renderAttemptControls }: ReaderProps) {
  const tr = projectText(language);
  const [data, setData] = useState<CollaborationMemberHistory | null>(null);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  const page = useRef<HTMLElement>(null);
  const ownSession = data?.member.sessionId === scopeSessionId && data.member.historical !== true;
  const conversation = useLocalAgentStore(state => ownSession && state.sessionId === scopeSessionId
    && state.projection?.sessionId === scopeSessionId ? state.projection : null);
  const focusedTask = data?.tasks.find(task => task.id === focusAttempt?.taskId
    && task.attempts.some(attempt => attempt.id === focusAttempt.attemptId));
  useLayoutEffect(() => { if (active) page.current?.focus({preventScroll:true}); }, [active]);
  useEffect(() => {
    if (!active) return;
    const controller = new AbortController();
    let timer: number | undefined;
    async function load() {
      try {
        const history = await readMemberHistory({ projectId, scopeSessionId, memberId }, controller.signal);
        if (!controller.signal.aborted) {
          setData(history);
          setError('');
          timer = window.setTimeout(load, 2500);
        }
      } catch (cause) {
        if (!controller.signal.aborted) { setData(null); setError(String(cause)); }
      }
    }
    void load();
    return () => { controller.abort(); window.clearTimeout(timer); };
  }, [projectId, scopeSessionId, memberId, active, retry]);
  return <section className="agent-tasks__page project-member-page" ref={page} tabIndex={-1} onKeyDown={event => {
    if (event.key === 'Escape' && !event.defaultPrevented && !event.nativeEvent.isComposing && !event.repeat) { event.preventDefault(); back(); }
  }}>
    <header className="document-preview__toolbar agent-tasks__toolbar">
      <IconButton icon="chevronLeft" size="compact" aria-label={tr('memberHistory.back')} aria-keyshortcuts="Escape" onClick={back} />
      <UiIcon name="subagents" size={16} />
      {data ? <MemberHistoryHeading data={data} language={language} conversation={conversation} /> : <strong>{tr('memberHistory.title')}</strong>}
    </header>
    <div className="agent-tasks__child-body project-member-history">
      {error ? <div role="alert"><p>{error}</p><Button onClick={() => setRetry(n => n + 1)}>{tr('retry')}</Button></div> :
        !data ? <p role="status">{tr('loading')}</p> : <>
          {data.member.roleDescription && <p className="project-member-role">{data.member.roleDescription}</p>}
          {conversation && <section className="project-member-conversation" aria-label={tr('memberHistory.conversation')}>
            <h3>{tr('memberHistory.conversation')}</h3>
            {conversation.timeline.length || conversation.assistantDraft ?
              <AgentConversationHistory projection={conversation} language={language} name={data.member.name} expanded /> :
              <p>{tr('memberHistory.noMessages')}</p>}
          </section>}
          {focusAttempt && !focusedTask && <p role="status">{tr('memberHistory.missingAttempt')}</p>}
          {!conversation && !data.tasks.length && <p>{tr('memberHistory.empty')}</p>}
          {data.tasks.slice().reverse().map((task, index) => <MemberTask key={task.id} task={task} target={{projectId,scopeSessionId,memberId}}
            first={focusedTask ? focusedTask.id === task.id : index === 0} language={language} active={active}
            focus={focusedTask?.id === task.id ? focusAttempt?.attemptId : undefined}
            renderAttemptControls={renderAttemptControls} sequence={data.throughSequence} />)}
        </>}
    </div>
  </section>;
}

export function MemberHistoryHeading({ data, language, conversation }: {
  data: CollaborationMemberHistory; language: UiLanguage; conversation?: SessionProjection | null;
}) {
  const tr = projectText(language);
  const current = data.tasks.flatMap(task => task.attempts).filter(a => ['running','waiting','queued'].includes(a.status));
  const { member } = data;
  const status = member.historical ? 'memberHistory.historical' : member.enabled === false ? 'disabled' : current.find(a => a.status === 'waiting')?.status ??
    current.find(a => a.status === 'running')?.status ?? current[0]?.status ?? 'idle';
  const assigned = [...new Set(current.map(a => a.registration.model || tr('runtimeDefault')))];
  const model = conversation?.agentContext?.model?.model || (assigned.length ? assigned.join(' · ') :
    member.model || member.templateModel || member.registrationDefaults?.model || tr('runtimeDefault'));
  return <><strong className="project-member-heading-name">{member.name}</strong>
    {conversation ? <SessionRunStatus language={language} run={conversation.run} /> :
      <small className="project-status" data-status={status}>{tr(status)}</small>}
    <span className="agent-tasks__model" title={tr(member.historical ? 'memberHistory.lastModel' :
      assigned.length ? 'memberHistory.activeModel' : 'memberHistory.defaultModel')}>
      <span>{model}</span>
    </span></>;
}

function MemberTask({ task, target, first, language, active, sequence, focus, renderAttemptControls }: {
  task: CollaborationTask; target: MemberHistoryTarget; first: boolean; language: UiLanguage; active: boolean; sequence: number; focus?: string; renderAttemptControls?: AttemptControls;
}) {
  const tr = projectText(language);
  const [open, setOpen] = useState(first);
  const original = task.title.trim();
  const subject = taskHeading(original);
  const heading = original.replace(/[。.!?！？]+$/, '') === subject ? original : subject;
  useLayoutEffect(() => { if (focus) setOpen(true); }, [focus]);
  return <details data-task-id={task.id} className="project-history-task" open={open} onToggle={event => setOpen(event.currentTarget.open)}>
    <DisclosureSummary><strong>{heading}</strong><small className="project-status" data-status={task.status}>{tr(task.status)}</small></DisclosureSummary>
    {open && <div className="project-history-turn">
      {original !== heading && <p className="project-assignment">{original}</p>}
      {!task.attempts.length && <p>{tr('memberHistory.noAttempts')}</p>}
      {task.attempts.map((attempt, index) => <MemberAttempt key={attempt.id} target={target} task={task} attempt={attempt} focused={focus === attempt.id} renderAttemptControls={renderAttemptControls}
        index={index} multiple={task.attempts.length > 1} latest={focus ? focus === attempt.id : index === task.attempts.length - 1} active={active} language={language} sequence={sequence} />)}
    </div>}
  </details>;
}

function MemberAttempt({ target, task, attempt, index, multiple, latest, active, language, sequence, focused, renderAttemptControls }: {
  target: MemberHistoryTarget; task: CollaborationTask; focused: boolean; renderAttemptControls?: AttemptControls; attempt: CollaborationAttempt; index: number; multiple: boolean;
  latest: boolean; active: boolean; language: UiLanguage; sequence: number;
}) {
  const tr = projectText(language);
  const [open, setOpen] = useState(latest);
  const taskId = task.id;
  const anchor = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!active || !focused) return;
    setOpen(true);
    anchor.current?.focus({preventScroll:true});
    anchor.current?.scrollIntoView({block:'nearest'});
  }, [active, focused]);
  const [detail, setDetail] = useState<Awaited<ReturnType<typeof readProjectAttempt>> | null>(null);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  const { projectId, scopeSessionId, memberId } = target;
  const visible = active && (!multiple || open);
  const refresh = useRef<(() => Promise<void>) | null>(null);
  useEffect(() => {
    if (!visible) return;
    const controller = new AbortController();
    refresh.current = projectAttemptReader({ projectId, scopeSessionId, memberId, taskId, attemptId:attempt.id }, controller.signal,
      reply => { setDetail(reply); setError(''); }, cause => { setDetail(null); setError(String(cause)); });
    return () => { controller.abort(); refresh.current = null; };
  }, [projectId, scopeSessionId, memberId, taskId, attempt.id, visible]);
  // Sealed attempts follow only changes to their own delivery and review.
  const revision = isAttemptActive(attempt.status) ? sequence : JSON.stringify([attempt.review, attempt.supervision, attempt.commandEvidence]);
  useEffect(() => { void refresh.current?.(); }, [projectId, scopeSessionId, memberId, taskId, attempt.id, visible, attempt.status, attempt.result, revision, retry]);
  const current = detail?.attempt ?? attempt;
  const body = <>
    <p className="project-history-model">{attempt.registration.name} · {attempt.registration.model || tr('runtimeDefault')}</p>
    {error ? <div role="alert"><p>{error}</p><Button onClick={() => setRetry(n => n + 1)}>{tr('retry')}</Button></div> :
      detail === null ? <p role="status">{tr('loading')}</p> : <>
        {!detail.activity?.length && !isAttemptActive(detail.attempt.status) && <p>{tr('memberHistory.noActivity')}</p>}
        <AttemptActivityPages target={{...target,taskId,attemptId:attempt.id}} latest={detail} deliveredText={current.result} status={detail.attempt.status} active={visible} language={language} />
      </>}
    {current.result && <article className="project-history-result"><h3>{tr('evidence')}</h3><ReadingMarkdown text={current.result} /></article>}
    {!!current.commandEvidence?.length && <details><DisclosureSummary>{tr('commandEvidence')}</DisclosureSummary>
      {current.commandEvidence.map(fact => <p key={fact.itemId}><code>{fact.itemId}</code> · {tr('commandStatus.' + fact.status)}
        {fact.exitCode !== undefined && ' · ' + tr('commandExit', {n:fact.exitCode})}{fact.reportedDiagnostic && <code>{' ' + fact.reportedDiagnostic}</code>}</p>)}
    </details>}
  </>;
  return <div data-attempt-id={attempt.id} ref={anchor} tabIndex={-1}>
    {!multiple ? <>{body}{renderAttemptControls?.(task, current)}</> : <details className="project-history-attempt" open={open} onToggle={event => setOpen(event.currentTarget.open)}>
    <DisclosureSummary>{tr('attemptNumber', { n:index + 1 })} · {tr(attempt.status)}</DisclosureSummary>{open && <>{body}{renderAttemptControls?.(task, current)}</>}
  </details>}</div>;
}
