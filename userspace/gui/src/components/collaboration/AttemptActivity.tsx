import { useEffect, useRef, useState, type ReactNode } from 'react';
import type { CollaborationAttemptActivity, CollaborationTaskStatus } from '@achbit/protocol';
import { readAttemptTool, readProjectAttempt, type AttemptIdentity, type AttemptToolTarget, type ToolContentPart } from '../../services/collaboration';
import { t, type UiLanguage } from '../../i18n';
import { shellStatusKey } from '../local-agent/shellProgress';
import { Button, DisclosureSummary, UiIcon } from '../../ui-components';
import { projectText } from './projectView';
import { CollaborationErrorNotice } from './CollaborationErrorNotice';
import { memberReadingPreview } from './MemberReadingSection';

function recentActivity(events: readonly CollaborationAttemptActivity[], deliveryItemId?: string) {
  const rows = new Map<string, { event: CollaborationAttemptActivity; texts: string[] }>();
  for (const event of events) {
    const key = event.itemId ? event.kind + ':' + event.itemId : 'event:' + event.sequence;
    if (event.kind === 'message' && event.itemId && event.itemId === deliveryItemId) continue;
    const previous = rows.get(key);
    const texts = event.kind==='message' ? [] : previous?.texts ?? [];
    if (event.text && !texts.includes(event.text)) texts.push(event.text);
    rows.delete(key);
    rows.set(key, { event: {
      ...event, label: event.label ?? previous?.event.label,
      commandPreview: event.commandPreview ?? previous?.event.commandPreview,
    }, texts });
  }
  return Array.from(rows, ([key, row]) => ({ key, ...row })).reverse();
}

function isExecutorInput(fact: CollaborationAttemptActivity) {
  return fact.kind === 'message' && fact.role === 'user' && fact.source !== 'achbit.userInput' && fact.phase !== 'turnStart';
}

function ExecutorInputDetails({events, language}: {events: CollaborationAttemptActivity[]; language: UiLanguage}) {
  const [open, setOpen] = useState(false);
  if (!events.length) return null;
  return <details data-member-diagnostic="executor-input" open={open} onToggle={event => {
    if (event.target === event.currentTarget) setOpen(event.currentTarget.open);
  }}>
    <DisclosureSummary>{language === 'zh-CN' ? '技术诊断 · 执行器原始输入' : 'Diagnostics · Original executor input'}</DisclosureSummary>
    {open && <ol className="project-activity-list">{recentActivity(events).map(({key, texts}) =>
      <li key={key}>{texts.map(text => <pre key={text}>{text}</pre>)}</li>)}</ol>}
  </details>;
}

export function AttemptActivityPages({target, latest, status, language, active, deliveryItemId, hideReplies}: {
  target: AttemptIdentity; latest: {activity?: CollaborationAttemptActivity[]; hostActivity?: CollaborationAttemptActivity[]; nextBeforeActivitySequence?: number | null};
  status: CollaborationTaskStatus; language: UiLanguage; active: boolean; deliveryItemId?: string; hideReplies?: 'sourced'|'native';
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
  const activity = shown?.activity ?? [];
  const publicEvents = activity.filter(fact => {
    if (before !== undefined || !hideReplies || fact.kind !== 'message') return true;
    return fact.role !== 'assistant' && !(hideReplies === 'native' && (!fact.role || fact.source === 'achbit.userInput'));
  });
  return <>{shown && <AttemptActivity active={active} target={target} deliveryItemId={deliveryItemId} events={publicEvents} status={status} language={language} />}
    <ExecutorInputDetails key={[attemptId, before].join(':')} events={activity.filter(isExecutorInput)} language={language}/>
    {before===undefined && !!latest.hostActivity?.length && <details><DisclosureSummary>{tr('memberHistory.hostEvidence')}</DisclosureSummary>
      <AttemptActivity active={active} target={target} events={latest.hostActivity} status={status} language={language}/></details>}
    {error ? <CollaborationErrorNotice language={language} error={error} onRetry={()=>setRetry(n=>n+1)}/> :
      !shown && <p role="status">{tr('loading')}</p>}
    {(before !== undefined || older != null) && <div className="project-actions">
      {before !== undefined && <Button size="compact" onClick={() => setBoundaries(stack => stack.slice(0,-1))}>{tr('activity.newerPage')}</Button>}
      {older != null && (before === undefined || older < before) &&
        <Button size="compact" onClick={() => setBoundaries(stack => [...stack,older])}>{tr('activity.olderPage')}</Button>}
    </div>}
  </>;
}

export function AttemptActivity({ events, status, language, deliveryItemId, target, active = true }: {
  events: readonly CollaborationAttemptActivity[]; deliveryItemId?: string; status: CollaborationTaskStatus; language: UiLanguage; target?: AttemptIdentity; active?: boolean;
}) {
  const tr = projectText(language);
  const rows = recentActivity(events.filter(fact => fact.phase !== 'turnStart' && !isExecutorInput(fact)), deliveryItemId);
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
        <strong>{event.commandPreview || event.label || (event.kind==='message' && event.role ? tr('activity.role.'+event.role) : undefined) || tr(event.kind === 'reasoning' && !event.text ? 'activity.reasoningPhase' : 'activity.' + event.kind)}</strong>
        {shell ? state && <small data-shell-status={state}>{t(language, state)}</small>
          : (event.kind === 'tool' || (event.kind === 'reasoning' && !event.text)) &&
            <small className="project-status" data-status={event.state}>{tr('activity.' + event.state)}</small>}
        {(!shell || !scopedTool) && time}
      </div>
    );
    const notes = texts.map(text=><ActivityNote key={text} text={text} language={language}/>);
    return <li key={key}>
      {scopedTool ? <RecordedTool key={JSON.stringify(scopedTool)} target={scopedTool} language={language} active={active} stage={event.state} heading={line}>
        {shell && time}{notes}
        {!!event.vendorChildren?.length && <details><DisclosureSummary>{tr('activity.vendorChildren')}</DisclosureSummary><ul>
          {event.vendorChildren.map(child=><li key={child.sessionId}><code>{child.sessionId}</code>{child.state && <> · {child.state}</>}</li>)}
        </ul></details>}
      </RecordedTool> : line}
      {!scopedTool && notes}
    </li>;
  })}</ol>;
  return <section className="project-activity" aria-label={tr('activity.title')}>
    {rows.length ? list(rows) : <p className="project-activity-pending">{tr('activity.pending.' + status)}</p>}
  </section>;
}

function ActivityNote({text,language}:{text:string;language:UiLanguage}) {
  const preview=memberReadingPreview(text,140);
  const [open,setOpen]=useState(false);
  if (text.trim()===preview) return <p className="project-activity-text">{text}</p>;
  return <details className="member-reading-message" open={open} onToggle={e=>{
    if(e.target===e.currentTarget)setOpen(e.currentTarget.open);
  }}><DisclosureSummary>{preview || projectText(language)('messageBody')}</DisclosureSummary>
    {open && <p className="project-activity-text">{text}</p>}</details>;
}

type ToolTextRenderer = (text: string, complete: boolean, part: ToolContentPart) => ReactNode;

export function RecordedTool({target, language, stage, heading, active, children, renderText, initiallyOpen = false, onDisclosureChange}: {
  target: AttemptToolTarget; language: UiLanguage; stage: string; heading: ReactNode; active: boolean; children?: ReactNode; renderText?: ToolTextRenderer;
  initiallyOpen?: boolean; onDisclosureChange?(open: boolean): void;
}) {
  const [open, setOpen] = useState(initiallyOpen);
  return <details className="project-recorded-tool" open={open} data-tool-item={target.itemId} onToggle={event => {
    if (event.target !== event.currentTarget || event.currentTarget.open === open) return;
    setOpen(event.currentTarget.open);
    onDisclosureChange?.(event.currentTarget.open);
  }}>
    <DisclosureSummary>{heading}</DisclosureSummary>
    {open && <div className="project-tool-record">
      {children}
      <ToolContent target={target} part="input" language={language} active={active} renderText={renderText} />
      <ToolContent key={stage} target={target} part="output" language={language} active={active} renderText={renderText} />
    </div>}
  </details>;
}

function ToolContent({target, part, language, active, renderText}: {target: AttemptToolTarget; part: ToolContentPart; language: UiLanguage; active: boolean; renderText?: ToolTextRenderer}) {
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
    {content && (content.text ? (renderText ? renderText(content.text, content.nextOffset === null, part) : <pre>{content.text}</pre>) :
      <p>{tr(content.available ? 'activity.emptyPart' : 'activity.unrecordedPart')}</p>)}
    {loading && <p role="status">{tr('loading')}</p>}
    {error ? <CollaborationErrorNotice language={language} error={error} onRetry={()=>setRetry(n=>n+1)}/> :
      !loading && content?.nextOffset != null && <Button size="compact" onClick={() => setOffset(content.nextOffset!)}>{tr('activity.moreContent')}</Button>}
  </section>;
}
