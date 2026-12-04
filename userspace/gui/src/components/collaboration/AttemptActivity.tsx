import { useEffect, useRef, useState, type ReactNode } from 'react';
import type { CollaborationAttemptActivity, CollaborationTaskStatus } from '@achbit/protocol';
import { readAttemptTool, readProjectAttempt, type AttemptIdentity, type AttemptToolTarget, type ToolContentPart } from '../../services/collaboration';
import { t, type UiLanguage } from '../../i18n';
import { shellStatusKey } from '../local-agent/shellProgress';
import { Button, DisclosureSummary, UiIcon } from '../../ui-components';
import { projectText } from './projectView';

function recentActivity(events: readonly CollaborationAttemptActivity[], deliveredText?: string) {
  const rows = new Map<string, { event: CollaborationAttemptActivity; texts: string[] }>();
  for (const event of events) {
    const key = event.kind === 'tool' && event.itemId ? 'tool:' + event.itemId : 'event:' + event.sequence;
    if (event.kind === 'message' && event.text && event.text.trim() === deliveredText?.trim()) continue;
    const previous = rows.get(key);
    const texts = previous?.texts ?? [];
    if (event.text && !texts.includes(event.text)) texts.push(event.text);
    rows.delete(key);
    rows.set(key, { event: {
      ...event, label: event.label ?? previous?.event.label,
      commandPreview: event.commandPreview ?? previous?.event.commandPreview,
    }, texts });
  }
  return Array.from(rows, ([key, row]) => ({ key, ...row })).reverse();
}

export function AttemptActivityPages({target, latest, status, language, active, deliveredText}: {
  target: AttemptIdentity; latest: {activity?: CollaborationAttemptActivity[]; nextBeforeActivitySequence?: number | null};
  status: CollaborationTaskStatus; language: UiLanguage; active: boolean; deliveredText?: string;
}) {
  const tr = projectText(language);
  const [boundaries, setBoundaries] = useState<number[]>([]);
  const [page, setPage] = useState<Awaited<ReturnType<typeof readProjectAttempt>> | null>(null);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  const before = boundaries.at(-1);
  const { projectId, taskId, attemptId, scopeSessionId, memberId } = target;
  useEffect(() => {
    setPage(null); setError('');
    if (!active || before === undefined) return;
    const controller = new AbortController();
    const scope = scopeSessionId && memberId ? { scopeSessionId, memberId } : {};
    void readProjectAttempt({projectId, taskId, attemptId, ...scope}, controller.signal, undefined, before)
      .then(reply => { if (!controller.signal.aborted) setPage(reply); },
        cause => { if (!controller.signal.aborted) setError(String(cause)); });
    return () => controller.abort();
  }, [projectId, taskId, attemptId, scopeSessionId, memberId, active, before, retry]);
  const shown = before === undefined ? latest : page;
  const older = shown?.nextBeforeActivitySequence;
  return <>{shown && <AttemptActivity active={active} target={target} deliveredText={deliveredText} events={shown.activity ?? []} status={status} language={language} />}
    {error ? <p role="alert">{error} <Button onClick={() => setRetry(n=>n+1)}>{tr('retry')}</Button></p> :
      !shown && <p role="status">{tr('loading')}</p>}
    {(before !== undefined || older != null) && <div className="project-actions">
      {before !== undefined && <Button size="compact" onClick={() => setBoundaries(stack => stack.slice(0,-1))}>{tr('activity.newerPage')}</Button>}
      {older != null && (before === undefined || older < before) &&
        <Button size="compact" onClick={() => setBoundaries(stack => [...stack,older])}>{tr('activity.olderPage')}</Button>}
    </div>}
  </>;
}

export function AttemptActivity({ events, status, language, deliveredText, target, active = true }: {
  events: readonly CollaborationAttemptActivity[]; deliveredText?: string; status: CollaborationTaskStatus; language: UiLanguage; target?: AttemptIdentity; active?: boolean;
}) {
  const tr = projectText(language);
  const rows = recentActivity(events, deliveredText);
  const pending = status === 'queued' || status === 'running' || status === 'waiting';
  if (!rows.length && !pending) return null;
  const clock = new Intl.DateTimeFormat(language, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const list = (items: typeof rows) => <ol className="project-activity-list">{items.map(({ key, event, texts }) => {
    const stamp = new Date(event.createdAt);
    const scopedTool = event.kind === 'tool' && event.itemId && target?.scopeSessionId && target.memberId ?
      {...target, scopeSessionId:target.scopeSessionId, memberId:target.memberId, itemId:event.itemId} : null;
    const shell = event.kind === 'tool' && Boolean(event.commandPreview || ['bash', 'powershell', 'commandExecution', 'execute'].includes(event.label ?? ''));
    const state = shell ? shellStatusKey(event.state) : undefined;
    const time = Number.isFinite(stamp.getTime()) && <time dateTime={stamp.toISOString()}>{clock.format(stamp)}</time>;
    const line = (
      <div className={shell ? 'project-activity-line project-activity-line--shell' : 'project-activity-line'}>
        <UiIcon name={shell ? 'terminal' : event.kind === 'tool' ? 'tool' : event.kind === 'message' ? 'session' : 'activity'} size={13} />
        <strong>{event.commandPreview || event.label || tr(event.kind === 'reasoning' && !event.text ? 'activity.reasoningPhase' : 'activity.' + event.kind)}</strong>
        {shell ? state && <small data-shell-status={state}>{t(language, state)}</small>
          : (event.kind === 'tool' || (event.kind === 'reasoning' && !event.text)) &&
            <small className="project-status" data-status={event.state}>{tr('activity.' + event.state)}</small>}
        {(!shell || !scopedTool) && time}
      </div>
    );
    const notes = texts.map(text => <p key={text} className="project-activity-text">{text}</p>);
    return <li key={key}>
      {scopedTool ? <RecordedTool key={JSON.stringify(scopedTool)} target={scopedTool} language={language} active={active} stage={event.state} heading={line}>
        {shell && <>{time}{notes}</>}
      </RecordedTool> : line}
      {(!shell || !scopedTool) && notes}
    </li>;
  })}</ol>;
  return <section className="project-activity" aria-label={tr('activity.title')}>
    <h3>{tr('activity.title')}</h3>
    {rows.length ? list(rows) : <p className="project-activity-pending">{tr('activity.pending.' + status)}</p>}
  </section>;
}

function RecordedTool({target, language, stage, heading, active, children}: {
  target: AttemptToolTarget; language: UiLanguage; stage: string; heading: ReactNode; active: boolean; children?: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return <details className="project-recorded-tool" open={open} data-tool-item={target.itemId} onToggle={event => setOpen(event.currentTarget.open)}>
    <DisclosureSummary>{heading}</DisclosureSummary>
    {open && <div className="project-tool-record">
      {children}
      <ToolContent target={target} part="input" language={language} active={active} />
      <ToolContent key={stage} target={target} part="output" language={language} active={active} />
    </div>}
  </details>;
}

function ToolContent({target, part, language, active}: {target: AttemptToolTarget; part: ToolContentPart; language: UiLanguage; active: boolean}) {
  const tr = projectText(language);
  const {projectId,scopeSessionId,memberId,taskId,attemptId,itemId} = target;
  const [offset, setOffset] = useState(0);
  const loadedOffset = useRef(-1);
  const [retry, setRetry] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [content, setContent] = useState<{text:string; available:boolean; nextOffset:number|null}>();
  useEffect(() => {
    if (!active || loadedOffset.current === offset) return;
    const controller = new AbortController();
    setLoading(true);
    setError('');
    void readAttemptTool({projectId,scopeSessionId,memberId,taskId,attemptId,itemId}, part, offset, controller.signal)
      .then(page => {
        if (controller.signal.aborted) return;
        loadedOffset.current = offset;
        setContent(previous => ({
          text: (offset ? previous?.text ?? '' : '') + page.text, available:page.available, nextOffset:page.nextOffset,
        }));
      }).catch(reason => { if (!controller.signal.aborted) setError(String(reason)); })
      .finally(() => { if (!controller.signal.aborted) setLoading(false); });
    return () => controller.abort();
  }, [projectId,scopeSessionId,memberId,taskId,attemptId,itemId,part,offset,retry,active]);
  return <section data-tool-part={part}>
    <strong>{tr('activity.' + part)}</strong>
    {content && (content.text ? <pre>{content.text}</pre> :
      <p>{tr(content.available ? 'activity.emptyPart' : 'activity.unrecordedPart')}</p>)}
    {loading && <p role="status">{tr('loading')}</p>}
    {error ? <p role="alert">{error} <Button size="compact" onClick={() => setRetry(n=>n+1)}>{tr('retry')}</Button></p> :
      !loading && content?.nextOffset != null && <Button size="compact" onClick={() => setOffset(content.nextOffset!)}>{tr('activity.moreContent')}</Button>}
  </section>;
}
