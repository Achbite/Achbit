import { useUiOwner } from '../../ui-ownership/useUiOwner';
import React, { useContext, useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { CollaborationAttempt, CollaborationEvent, CollaborationMember, CollaborationRule, CollaborationSnapshot, CollaborationTask } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, DisclosureSummary, IconButton, PanelHeader, UiIcon } from '../../ui-components';
import { collaboration, readEarlierEvents } from '../../services/collaboration';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { useSessionStatuses } from '../../state/useSessionStatuses';
import { SessionRunStatus } from '../local-agent/SessionRunStatus';
import { requestReader, type ProjectWorkTarget } from '../local-agent/readerState';
import { PairingControl } from './PairingControl';
import { ApplyTemplate } from './TemplateLibrary';
import { DispatchEditor, DutyEditor, MemberEditor } from './ProjectEditors';
import { memberActivity, projectAttention, projectText, supervisionStage, taskHeading, useProject, waitReference } from './projectView';
import { RegistryNavigation } from './registryNavigation';
import { runnerNames } from './useRegistrations';
import { EvidenceRequests, MessageReviewRules } from './ProjectGovernance';
import { MemberModelControl } from './MemberModelControl';
import { ProjectBus } from './ProjectBus';
import { MemberHistoryPage } from './MemberHistoryPage';
import './collaboration.css';
import './projectPanel.css';

type Tr = ReturnType<typeof projectText>;
type AttemptTarget = NonNullable<ProjectWorkTarget['attempt']>;
type Editor = { kind: 'member'; initial: CollaborationMember } | { kind: 'rule'; initial: CollaborationRule } | { kind: 'dispatch' } | { kind: 'template' };

function emptyMember(): CollaborationMember {
  return { id: crypto.randomUUID(), name: '', registrationId: '', contacts: [], subscriptions: [],
    canDelegate: false, canBroadcast: false, enabled: true, revision: 0 };
}
function emptyRule(): CollaborationRule {
  return { id: crypto.randomUUID(), name: '', source: 'event', targetId: '', enabled: false, eventType: '', tag: '', revision: 0 };
}

function MemberHistoryLink({ member, activity, language, read }: {
  member: CollaborationMember; activity: ReturnType<typeof memberActivity>; language: UiLanguage; read(): void;
}) {
  const tr = projectText(language);
  return <Button className="project-member-link" size="compact" data-history-member={member.id} onClick={read}
    aria-label={tr('memberHistory.open', { name: member.name })}>
    <span className="project-member-avatar" aria-hidden="true">{Array.from(member.name.trim())[0]?.toLocaleUpperCase(language)}</span>
    <strong className="project-member-name">{member.name}</strong>
    {activity.kind === 'session' ? <SessionRunStatus language={language} run={activity.run} /> :
      <small className="project-status" data-status={activity.status}>{tr(activity.status)}</small>}
    <UiIcon name="chevronRight" size={12}/>
  </Button>;
}

function SessionMembersPanel({ tr, count, busy, manage, children }: {
  tr: Tr; count?: number; busy?: boolean; manage(trigger: HTMLButtonElement): void; children: React.ReactNode;
}) {
  return <section className="project-panel project-session-members" aria-busy={busy}>
    <PanelHeader><h3>{tr('sessionMembers')}{count !== undefined && <> <small className="project-count">{count}</small></>}</h3>
      <IconButton data-project-manage size="compact" icon="more" disabled={busy} aria-label={tr('teamManagement')}
        onClick={event => manage(event.currentTarget)} /></PanelHeader>
    {children}
  </section>;
}

function TeamSetupActions({ tr, busy, addMember, applyTemplate }: {
  tr: Tr; busy?: boolean; addMember(): void; applyTemplate(): void;
}) {
  return <div className="project-actions">
    <Button size="compact" disabled={busy} onClick={addMember}><UiIcon name="plus" size={13} />{tr('addMember')}</Button>
    <Button size="compact" disabled={busy} onClick={applyTemplate}>{tr('applyTemplate')}</Button>
  </div>;
}

function SessionMembers({ data, sessionId, language, read, manage }: {
  data: CollaborationSnapshot; sessionId: string; language: UiLanguage; read(id: string): void; manage(trigger: HTMLButtonElement): void;
}) {
  const tr = projectText(language);
  const statuses = useSessionStatuses();
  const members = [...data.members].sort((a,b) => Number(b.sessionId===sessionId) - Number(a.sessionId===sessionId) ||
    a.name.localeCompare(b.name, language));
  return <SessionMembersPanel tr={tr} count={members.length} manage={manage}>
    {members.map(member => <MemberHistoryLink key={member.id} member={member} language={language} read={() => read(member.id)}
      activity={memberActivity(member.enabled, (data.waiting ?? []).some(wait => wait.memberId===member.id),
        member.sessionId ? statuses[member.sessionId]?.run : null, data.tasks.filter(task => task.memberId===member.id))} />)}
    {!members.length && <p>{tr('noEligibleMember')}</p>}
  </SessionMembersPanel>;
}

function MemberRow({ member, activity, snapshot, language, edit, refresh, read }: {
  member: CollaborationMember; activity: ReturnType<typeof memberActivity>; snapshot: CollaborationSnapshot;
  language: UiLanguage; edit(m: CollaborationMember): void; refresh(): void; read(): void;
}) {
  const tr = projectText(language);
  const [expanded, setExpanded] = useState(false);
  const contacts = member.contacts.map(id => snapshot.members.find(row => row.id === id)?.name ?? id);
  return <div className="project-member">
    <div className="project-member-row">
      <MemberHistoryLink member={member} activity={activity} language={language} read={read} />
      <IconButton size="compact" icon="more" aria-label={tr('memberHistory.settings', { name: member.name })}
        aria-expanded={expanded} onClick={() => setExpanded(value => !value)} />
    </div>
    {expanded && <div className="project-member-body">
      {member.roleDescription && <p>{member.roleDescription}</p>}
      {contacts.length > 0 && <p>{tr('contacts')} · {contacts.join(language === 'zh-CN' ? '、' : ', ')}</p>}
      <MemberModelControl member={member} snapshot={snapshot} language={language} onSave={refresh} />
      <Button size="compact" onClick={() => edit(member)} aria-label={tr('editName', { name: member.name })}>
        <UiIcon name="compose" size={13} />{tr('editMember')}
      </Button>
    </div>}
  </div>;
}

function Organization({ data, edit, tr, sessionId, language, refresh, read }: {
  data: CollaborationSnapshot; language: UiLanguage; edit(m: CollaborationMember): void; tr: Tr; sessionId: string; refresh(): void;
  read(memberId: string): void;
}) {
  const sessionStatuses = useSessionStatuses();
  function branch(managerId: string | undefined, visited: Set<string>) {
    const members = data.members.filter(member => (member.managerId || undefined) === managerId && !visited.has(member.id));
    return members.length > 0 && <ul>{members.map(member => {
      const waiting = (data.waiting ?? []).some(wait => wait.memberId === member.id);
      const work = data.tasks.filter(task => task.memberId === member.id);
      const activity = memberActivity(member.enabled, waiting, member.sessionId ? sessionStatuses[member.sessionId]?.run : null, work);
      return <li key={member.id}>
        <MemberRow member={member} activity={activity} snapshot={data} language={language} edit={edit} refresh={refresh} read={() => read(member.id)} />
        {branch(member.id, new Set([...visited, member.id]))}
      </li>;
    })}</ul>;
  }
  return <div className="project-tree">{data.members.length > 0 && !data.members.some(m => m.sessionId === sessionId) && <strong>{tr('lead')}</strong>}{branch(undefined, new Set())}
    {!data.members.length && <p>{tr('noEligibleMember')}</p>}</div>;
}

function AttemptControls({projectId, language, task, attempt:a, snapshot, active, open, refresh}: {
  projectId:string; language:UiLanguage; task:CollaborationTask; attempt:CollaborationAttempt; snapshot:CollaborationSnapshot|null;
  active:boolean; open(target:AttemptTarget):void; refresh():void;
}) {
  const tr = projectText(language);
  const [reviewNote, setReviewNote] = useState('');
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState('');
  const requestKeys = useRef(new Map<string,string>());
  const target = {taskId:task.id, attemptId:a.id};
  async function apply(key:string, action:(id:string)=>Promise<unknown>) {
    if (busy) return;
    setBusy(true); setNotice('');
    const requestId = requestKeys.current.get(key) ?? crypto.randomUUID();
    requestKeys.current.set(key, requestId);
    try { await action(requestId); setNotice(tr('saved')); refresh(); }
    catch (error) { setNotice(String(error)); }
    finally { setBusy(false); }
  }
  const changeTask = (action:'retry'|'cancel') => void apply(action + a.id, id => collaboration.changeTask(action,projectId,task.id,id));
  const latest = task.attempts.at(-1)?.id === a.id;
  const supervision = a?.supervision;
  const triage = supervision?.triageTaskId ? snapshot?.tasks.find(t => t.id === supervision.triageTaskId) : undefined;
  const source = snapshot?.tasks.flatMap(t => t.attempts).find(row => row.supervision?.triageTaskId === target.taskId)?.supervision;
  const memberName = (id: string) => snapshot?.members.find(m => m.id === id)?.name ?? id;
  const opinions = a?.review ? snapshot?.tasks.filter(task =>
    task.opinionFor?.taskId === target.taskId && task.opinionFor.attemptId === target.attemptId
    && task.opinionFor.decisionId === a.review?.decisionId) ?? [] : [];
  function review(decision:'accept'|'revise') {
    const decisionId = a.review?.decisionId;
    if (!decisionId || a.review?.status!=='pending') return;
    void apply(JSON.stringify([decisionId,decision,reviewNote]), id =>
      collaboration.review({projectId,...target},decisionId,decision,reviewNote,id));
  }
  return <details className="project-attempt-controls"><DisclosureSummary>{tr('taskManagement')}</DisclosureSummary>
    <div className="project-attempt-options">
      {latest && (task.status === 'failed' || task.status === 'cancelled') &&
        <Button size="compact" disabled={busy} onClick={() => changeTask('retry')}>{tr('retryTask')}</Button>}
      {latest && ['queued','running','waiting'].includes(task.status) && <Button size="compact" disabled={busy || task.cancelRequested}
        onClick={() => changeTask('cancel')}>{tr(task.cancelRequested ? 'cancelling' : 'cancelTask')}</Button>}
      {task.dependsOn.length > 0 && <p>{tr('dependsOn')} · {task.dependsOn.map(id => {
        const dependency = snapshot?.tasks.find(row=>row.id===id);
        return dependency ? taskHeading(dependency.title) : id;
      }).join(', ')}</p>}
      {supervision && <section className="project-panel project-supervision"><h3>{tr('supervision')}</h3>
        <p>{tr('supervision.' + supervisionStage(supervision, triage))} · {memberName(task.memberId)}
          {supervision.ownerId && <> → {memberName(supervision.ownerId)}</>}</p>
        <p>{supervision.reason === 'planner_role_changed' ? tr('supervision.roleChanged') : supervision.reason}</p>
        {supervision.inspectedBy && <p>{tr('supervision.inspected')} · {memberName(supervision.inspectedBy)}</p>}
        {triage?.attempts.at(-1) && <Button size="compact" onClick={() => open({taskId: triage.id, attemptId: triage.attempts.at(-1)!.id})}>{tr('supervision.work')}</Button>}
        {(supervision.messageId || supervision.deliveryId) && <details><DisclosureSummary>{tr('supervision.notification')}</DisclosureSummary>
          <dl className="project-fields">{supervision.messageId && <><dt>{tr('supervision.messageId')}</dt><dd>{supervision.messageId}</dd></>}
          {supervision.deliveryId && <><dt>{tr('supervision.deliveryId')}</dt><dd>{supervision.deliveryId}</dd></>}</dl></details>}
      </section>}
      {source && <Button size="compact" onClick={() => open({taskId: source.taskId, attemptId: source.attemptId})}>{tr('supervision.source')}</Button>}
      {active && a.registration.launchMode === 'manual' && ['queued','running'].includes(a.status) && <PairingControl language={language}
        projectId={projectId} memberId={task.memberId} taskId={target.taskId} attemptId={target.attemptId} />}
      {a.review && <section className="project-panel project-delivery-review">
        <PanelHeader><h3>{tr('review')}</h3><small>{tr('review.' + a.review.status)}</small></PanelHeader>
        {a.review.ownerId && <p>{tr('review.owner')} · {memberName(a.review.ownerId)}</p>}
        {a.review.decidedBy && <p>{tr('review.decidedBy')} · {a.review.decidedBy === '@user' ? tr('review.user') : memberName(a.review.decidedBy)}</p>}
        {opinions.map(task => {
          const attempt = task.attempts.at(-1);
          return attempt && <Button key={task.id} size="compact" onClick={() => open({taskId:task.id, attemptId:attempt.id})}>
            {tr('review.opinion')} · {memberName(task.memberId)} · {tr(attempt.status)}<UiIcon name="chevronRight" size={12}/>
          </Button>;
        })}
        {a.review.status === 'pending' ? <details key={a.review.decisionId} className="project-manual-review">
          <DisclosureSummary>{tr('review.manual')}</DisclosureSummary>
          <label>{tr('review.note')}<textarea value={reviewNote} onChange={e => setReviewNote(e.target.value)} /></label>
          <div className="project-actions">{(['accept','revise'] as const).map(decision => <Button key={decision} size="compact" disabled={busy}
            onClick={() => void review(decision)}>{tr('review.' + decision)}</Button>)}</div>
        </details> : a.review.note && <p>{a.review.note}</p>}
      </section>}
      <details><DisclosureSummary>{tr('binding')}</DisclosureSummary><dl className="project-fields">
        <dt>{tr('binding')}</dt><dd>{a.registration.name}</dd>
        <dt>{tr('runner')}</dt><dd>{runnerNames[a.registration.kind]}</dd>
        <dt>{tr('model')}</dt><dd>{a.registration.model || tr('runtimeDefault')}{a.sources && ' · ' + tr('from.' + a.sources.model)}</dd>
        <dt>{tr('effort')}</dt><dd>{a.registration.effort || tr('runtimeDefault')}{a.sources && ' · ' + tr('from.' + a.sources.effort)}</dd>
        {a.sources?.templateId && <><dt>{tr('template')}</dt><dd>{a.sources.templateId}</dd></>}
      </dl></details>
      <details><DisclosureSummary>{tr('references')}</DisclosureSummary><dl className="project-fields">
        <dt>{tr('task')}</dt><dd>{target.taskId}</dd>
        <dt>{tr('attempt')}</dt><dd>{target.attemptId}</dd>
        {a.replyTo && <><dt>{tr('waiting')}</dt><dd>{a.replyTo}</dd></>}
        {a.sessionId && <><dt>{tr('sessionId')}</dt><dd>{a.sessionId}</dd></>}
        {a.runId && <><dt>Run</dt><dd>{a.runId}</dd></>}
      </dl></details>
      {notice && <p role="status">{notice}</p>}
    </div>
  </details>;
}

function WaitRow({ snapshot, events, memberId, replyTo, tr, openAttempt }: {
  snapshot: CollaborationSnapshot; events: CollaborationEvent[]; memberId: string; replyTo?: string; tr: Tr; openAttempt?(): void;
}) {
  const original = replyTo ? waitReference(snapshot, events, replyTo) : undefined;
  const sender = snapshot.members.find(member => member.id === memberId)?.name ?? memberId;
  const peers = original?.recipients.flatMap(id => snapshot.members.find(member => member.id === id)?.name ?? []);
  return <div className="project-wait-row">
    <span>{sender}{peers?.length ? <> → {peers.join(', ')}</> : null}</span>
    {original?.title && <small className="project-work-title">{original.title}</small>}
    {replyTo && <details className="project-reference"><DisclosureSummary>{tr('reference')}</DisclosureSummary><code>{replyTo}</code></details>}
    {openAttempt && <Button size="compact" onClick={openAttempt}>{tr('attempt')}<UiIcon name="chevronRight" size={12}/></Button>}
  </div>;
}

export type ProjectSetupAction = 'manage' | 'member' | 'template';

type ProjectWorkspaceProps = {
  project: ProjectWorkTarget; parentSessionId: string; language: UiLanguage; active: boolean; onClose?(): void;
  onNavigate?(target: ProjectWorkTarget): void;
  initialSetup?: ProjectSetupAction; focusOnOpen?: boolean;
};
function readAttempt(snapshot:CollaborationSnapshot|null, sessionId:string, target:AttemptTarget, returnToRail:boolean) {
  const task=snapshot?.tasks.find(t=>t.id===target.taskId && t.attempts.some(a=>a.id===target.attemptId));
  if (!task || !snapshot) return false;
  requestReader(sessionId,{kind:'agent',parentSessionId:sessionId,project:{
    projectId:snapshot.projectId,memberId:task.memberId,attempt:target,returnToRail,
  }});
  return true;
}

function ProjectMemberReader({project, parentSessionId, language, active, onClose, onNavigate}:ProjectWorkspaceProps) {
  const {snapshot,error,refresh}=useProject(project.projectId,active,parentSessionId,false);
  const tr=projectText(language);
  const back=()=>project.returnToRail && onClose ? onClose() : onNavigate ? onNavigate({projectId:project.projectId}) :
    requestReader(parentSessionId,{kind:'agent',parentSessionId,project:{projectId:project.projectId}});
  const [missing,setMissing]=useState(false);
  useEffect(()=>{
    if (active && snapshot && project.attempt && !project.memberId) {
      if (readAttempt(snapshot,parentSessionId,project.attempt,!!onNavigate || !!project.returnToRail)) onNavigate?.({projectId:project.projectId});
      else setMissing(true);
    }
  },[active,snapshot,parentSessionId,project,onNavigate]);
  const open=(target:AttemptTarget)=>setMissing(!readAttempt(snapshot,parentSessionId,target,!!project.returnToRail));
  if (!project.memberId) return <section className="project-panel" onKeyDown={ev=>{if(ev.key==='Escape'){ev.preventDefault();back();}}}>
    <Button autoFocus size="compact" onClick={back}>{tr('backOverview')}</Button>
    <p role={error || missing ? 'alert' : 'status'}>{error || tr(missing?'memberHistory.missingAttempt':'loading')}</p></section>;
  return <><MemberHistoryPage projectId={project.projectId} scopeSessionId={parentSessionId}
    memberId={project.memberId} focusAttempt={project.attempt} language={language} active={active} back={back}
    renderAttemptControls={(task,attempt)=><AttemptControls key={attempt.id} projectId={project.projectId} task={task} attempt={attempt}
      language={language} active={active} snapshot={snapshot} refresh={refresh} open={open} />}/>
    {missing && <p role="alert">{tr('memberHistory.missingAttempt')}</p>}</>;
}

export function DraftProjectWorkspace({ projectId, language, onClose, onSetup }: {
  projectId: string; language: UiLanguage; onClose(): void; onSetup(action: ProjectSetupAction): void;
}) {
  const tr = projectText(language);
  const name = useLocalAgentStore(s => s.catalog.projects.find(p => p.id === projectId)?.title ?? projectId);
  const prepare = useLocalAgentStore(s => s.prepareDraftCollaboration);
  const busy = useLocalAgentStore(s => s.submitting || s.modelSettingsBusy || s.subagentSettingsBusy);
  const [error, setError] = useState('');
  async function openSetup(action: ProjectSetupAction) {
    setError('');
    onSetup(action);
    try { await prepare(); } catch (cause) { setError(String(cause)); }
  }
  return <div className="project-work project-workspace" onKeyDown={event => {
    if (event.key === 'Escape' && !event.defaultPrevented) { event.preventDefault(); onClose(); }
  }}>
    <div className="project-overview">
      <PanelHeader className="project-rail-heading">
        <IconButton size="compact" icon="arrowUp" className="project-return-arrow" aria-label={tr('backChat')} onClick={onClose} />
        <div><h2>{tr('project')}</h2><small>{name}</small></div>
      </PanelHeader>
      <SessionMembersPanel tr={tr} busy={busy} manage={() => void openSetup('manage')}>
        <TeamSetupActions tr={tr} busy={busy} addMember={() => void openSetup('member')} applyTemplate={() => void openSetup('template')} />
        {error && <p role="alert">{error}</p>}
      </SessionMembersPanel>
    </div>
  </div>;
}

export function ProjectWorkspace(props: ProjectWorkspaceProps) {
  const {project,parentSessionId}=props;
  if (project.memberId || project.attempt) return <ProjectMemberReader key={JSON.stringify([parentSessionId,project.projectId,project.memberId])} {...props}/>;
  return <ProjectWorkOverview key={JSON.stringify([parentSessionId,project.projectId])} {...props}/>;
}
function ProjectWorkOverview({ project, parentSessionId, language, active, onClose, onNavigate, initialSetup, focusOnOpen = true }: ProjectWorkspaceProps) {
  const { projectId } = project;
  const openRegistry = useContext(RegistryNavigation);
  const placement = onNavigate ? 'rail' : 'reader';
  const identity = useUiOwner('collaboration.project', undefined, { projectId, placement });
  const tr = projectText(language);
  const projectName = useLocalAgentStore(s => s.catalog.projects.find(p => p.id === projectId)?.title ?? projectId);
  const { snapshot, error, refresh } = useProject(projectId, active, parentSessionId);
  const [earlier, setEarlier] = useState<CollaborationEvent[]>([]);
  const [loadingHistory, setLoadingHistory] = useState(false);
  const historyRead = useRef<AbortController | null>(null);
  useEffect(() => () => historyRead.current?.abort(), [projectId, active]);
  const events = [...new Map([...earlier, ...(snapshot?.events ?? [])].map(row => [row.sequence, row])).values()].sort((a,b) => a.sequence - b.sequence);
  const historyBoundary = events.find((event, i) => event.sequence > (events[i - 1]?.sequence ?? 0) + 1)?.sequence;
  async function previousEvents() {
    if (!historyBoundary || loadingHistory) return;
    const owner = new AbortController();
    historyRead.current = owner;
    setLoadingHistory(true);
    try {
      const page = await readEarlierEvents(projectId, historyBoundary, owner.signal, parentSessionId);
      if (!owner.signal.aborted) setEarlier(current => [...page, ...current]);
    } catch (cause) { if (!owner.signal.aborted) setReceipt(String(cause)); }
    finally { if (owner === historyRead.current) setLoadingHistory(false); }
  }
  const [editor, setEditor] = useState<Editor | null>(() => {
    if (initialSetup === 'member') return { kind: 'member', initial: emptyMember() };
    if (initialSetup === 'template') return { kind: 'template' };
    return null;
  });
  const [management, setManagement] = useState(!!initialSetup);
  const overview = useRef<HTMLDivElement>(null);
  const homeScroll = useRef(0);
  const managingBefore = useRef(!!initialSetup);
  const managementOrigin = useRef<HTMLElement | null>(null);
  function manage(trigger: HTMLButtonElement) {
    homeScroll.current = overview.current?.scrollTop ?? 0;
    managementOrigin.current = trigger;
    setManagement(true);
  }
  const [receipt, setReceipt] = useState('');
  const [busy, setBusy] = useState(false);
  const head = useRef<HTMLHeadingElement>(null);
  const workspace = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (managingBefore.current === management || !overview.current) return;
    managingBefore.current = management;
    overview.current.scrollTop = management ? 0 : homeScroll.current;
    const trigger = managementOrigin.current;
    const destination = management ? head.current : trigger?.isConnected && trigger.getClientRects().length
      ? trigger : overview.current.querySelector<HTMLElement>('[data-project-manage]');
    destination?.focus({preventScroll:true});
  }, [management]);
  useLayoutEffect(() => {
    if (active && focusOnOpen && !workspace.current?.contains(document.activeElement)) head.current?.focus({ preventScroll: true });
  }, [active, focusOnOpen]);
  const readerTrigger=useRef<HTMLElement|null>(null);
  const readMember = (memberId:string) => {
    readerTrigger.current?.focus({preventScroll:true});
    requestReader(parentSessionId,{kind:'agent',parentSessionId,project:{projectId,memberId,returnToRail:placement==='rail'}});
  };
  const open = (target: AttemptTarget) => {
    readerTrigger.current?.focus({preventScroll:true});
    if (!readAttempt(snapshot,parentSessionId,target,placement==='rail')) setReceipt(tr('memberHistory.missingAttempt'));
  };
  useEffect(() => {
    if (!active) return;
    const backOnEscape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing || event.repeat || document.querySelector('dialog[open]')) return;
      const focused = document.activeElement;
      if (focused !== document.body && !workspace.current?.contains(focused)) return;
      if (focused?.matches('select, input, textarea, [contenteditable="true"]')) return;
      if (!management && !onClose) return;
      event.preventDefault();
      if (management) setManagement(false);
      else onClose?.();
    };
    window.addEventListener('keydown', backOnEscape);
    return () => window.removeEventListener('keydown', backOnEscape);
  }, [active, management, onClose]);
  const attention = snapshot ? projectAttention(snapshot) : null;
  const humanCount = (snapshot?.evidenceRequests ?? []).filter(request => request.status === 'human').length
    + (attention?.incidents ?? []).filter(item => item.stage==='human').length
    + (attention?.reviews ?? []).filter(item => !item.attempt.review?.ownerId || item.attempt.review.recovery).length;
  const name = (id: string) => snapshot?.members.find(m => m.id === id)?.name ?? id;
  const runAction = async (run: () => Promise<string>) => {
    if (busy) return;
    setBusy(true); setReceipt('');
    try { setReceipt(await run()); refresh(); } catch (cause) { setReceipt(String(cause)); } finally { setBusy(false); }
  };
  return <div ref={workspace} className="project-work project-workspace" onClickCapture={event=>{
    readerTrigger.current=event.target instanceof Element ? event.target.closest<HTMLElement>('button') : null;
  }}>
    <div ref={overview} className="project-overview">
      <PanelHeader className="project-rail-heading">
        {management ? <IconButton data-project-overview-back size="compact" icon="arrowUp" className="project-return-arrow"
          aria-label={tr('backOverview')} title={tr('backOverview') + ' (Esc)'} aria-keyshortcuts="Escape" onClick={() => setManagement(false)} /> : onClose && <IconButton {...identity.action('close', 'click')} size="compact" onClick={onClose} aria-label={tr('backChat')}
          aria-keyshortcuts="Escape" title={tr('backChat') + ' (Esc)'} className="project-return-arrow" icon="arrowUp" />}
        <div><h2 ref={head} tabIndex={-1}>{tr(management ? 'teamManagement' : 'project')}</h2><small>{projectName}</small></div>
        {management && snapshot && <Button size="compact" variant="secondary" disabled={!snapshot.members.some(m=>m.enabled)}
          data-project-dispatch onClick={()=>setEditor({kind:'dispatch'})}><UiIcon name="plus" size={13}/>{tr('dispatch')}</Button>}
        {!management && humanCount > 0 && <Button className="project-human-notice" size="compact" onClick={e => manage(e.currentTarget)}>
          <UiIcon name="shield" size={13}/>{tr('needsHumanCount',{n:humanCount})}</Button>}
      </PanelHeader>
      {error && <p role="alert">{error} <Button onClick={refresh}>{tr('retry')}</Button></p>}
      {!snapshot && !error && <p role="status">{tr('loading')}</p>}
      {snapshot && <>
        <div className="project-home-sections" hidden={management}>
          <SessionMembers data={snapshot} sessionId={parentSessionId} language={language} read={readMember} manage={manage}/>
        <ProjectBus events={events} members={snapshot.members} tasks={snapshot.tasks} language={language} name={name} inspect={readMember}
          open={open} earlier={historyBoundary !== undefined} loading={loadingHistory} loadEarlier={() => void previousEvents()} />
        </div>
        {management && <>
        <EvidenceRequests key={projectId} snapshot={snapshot} language={language} refresh={refresh} openAttempt={open}/>
        {attention && (attention.incidents.length > 0 || attention.reviews.length > 0 || attention.waiting.length > 0 || attention.memberWaits.length > 0) && <section className="project-panel project-attention">
          <h3><UiIcon name="activity" size={15}/>{tr('attention')}</h3>
          {attention.incidents.length > 0 && <details className="project-incidents"><DisclosureSummary><i data-status="pending" />{tr('supervision')} <b>{attention.incidents.length}</b></DisclosureSummary>
            {attention.incidents.map(({ task, attempt, supervision, stage }) => <Button {...identity.action('incident', 'click', { taskId: task.id, attemptId: attempt.id })}
              size="compact" key={attempt.id} title={task.title} onClick={() => open({ taskId: task.id, attemptId: attempt.id })}>
              {name(task.memberId)}{supervision.ownerId && ' → ' + name(supervision.ownerId)} · {tr('supervision.' + stage)}</Button>)}</details>}
          {attention.reviews.length > 0 && <details><DisclosureSummary><i data-status="pending" />{tr('review.pending')} <b>{attention.reviews.length}</b></DisclosureSummary>
            {attention.reviews.map(({ task, attempt }) => <Button size="compact" key={attempt.id} onClick={() => open({ taskId: task.id, attemptId: attempt.id })}>
              {name(task.memberId)} · <span className="project-work-title">{taskHeading(task.title)}</span></Button>)}</details>}
          {(attention.waiting.length > 0 || attention.memberWaits.length > 0) && <details><DisclosureSummary><i data-status="waiting" />{tr('waiting')} <b>{attention.waiting.length + attention.memberWaits.length}</b></DisclosureSummary>
            {attention.waiting.map(({ task, attempt }) => <WaitRow key={attempt.id} snapshot={snapshot} events={events} memberId={task.memberId}
              replyTo={attempt.replyTo} tr={tr} openAttempt={() => open({ taskId: task.id, attemptId: attempt.id })} />)}
            {attention.memberWaits.map(wait => <WaitRow key={wait.requestId} snapshot={snapshot} events={events} memberId={wait.memberId} replyTo={wait.replyTo} tr={tr} />)}</details>}
        </section>}
        <section className="project-panel project-organization">
          <details className="project-team-actions">
            <DisclosureSummary><span className="project-section-name"><UiIcon name="subagents" size={15}/>{tr('organization')} <small className="project-count">{snapshot.members.length}</small></span>
              <span className="project-team-manage">{tr('manage')}</span></DisclosureSummary>
            <TeamSetupActions tr={tr} addMember={() => setEditor({ kind: 'member', initial: emptyMember() })}
              applyTemplate={() => setEditor({ kind: 'template' })} />
          </details>
          <Organization data={snapshot} language={language} tr={tr} sessionId={parentSessionId} refresh={refresh}
            read={readMember}
            edit={m => setEditor({ kind: 'member', initial: { ...m } })} />
        </section>
        <MessageReviewRules key={projectId} snapshot={snapshot} language={language} refresh={refresh} openAttempt={(taskId, attemptId) => open({taskId, attemptId})}/>
        <details className="project-panel project-event-fold project-duty"><DisclosureSummary><UiIcon name="adjustments" size={15}/>{tr('dutySources')} <small>{snapshot.rules.length}</small></DisclosureSummary>
          <Button size="compact" onClick={() => setEditor({ kind: 'rule', initial: emptyRule() })}><UiIcon name="plus" size={13}/>{tr('addRule')}</Button>
          {!snapshot.rules.length && <p>{tr('noRules')}</p>}
          {snapshot.rules.map(rule => <div className="project-item" key={rule.id}>
            <strong>{rule.name}</strong> · {tr(rule.enabled ? 'enabled' : 'disabled')}<small>{tr(rule.source)} · {rule.source === 'event' ? [rule.eventType, rule.tag].filter(Boolean).join(' / ') : tr('seconds', { n: rule.intervalSeconds ?? 0 })} → {name(rule.targetId)}</small>
            {rule.lastSequence != null && <small>{tr('sequence', { n: rule.lastSequence })} {rule.lastOccurrence}</small>}
            <div className="project-actions"><Button size="compact" onClick={() => setEditor({ kind: 'rule', initial: { ...rule } })}>{tr('edit')}</Button>
              <Button size="compact" disabled={busy} onClick={() => void runAction(async () => {
                const observed = await collaboration.previewRule(projectId, rule.id);
                return [tr('preview'), name(observed.targetId), tr(observed.eligible ? 'eligible' : 'ineligible'), observed.reason].filter(Boolean).join(' · ');
              })}>{tr('preview')}</Button></div>
          </div>)}</details>
        {openRegistry && <Button {...identity.action('registry', 'click')} className="project-open-registry" size="compact" onClick={openRegistry}><UiIcon name="settings" size={14}/>{tr('openRegistry')}<UiIcon name="chevronRight" size={12}/></Button>}
        </>}
        {editor && <>{editor.kind === 'member' ? <MemberEditor language={language} snapshot={snapshot} initial={editor.initial} onClose={() => setEditor(null)} onSave={() => { setEditor(null); refresh(); }}/>
          : editor.kind === 'rule' ? <DutyEditor language={language} snapshot={snapshot} initial={editor.initial} onClose={() => setEditor(null)} onSave={() => { setEditor(null); refresh(); }}/>
          : editor.kind === 'template' ? <ApplyTemplate language={language} snapshot={snapshot} onClose={() => setEditor(null)} onSave={() => { setEditor(null); refresh(); }} />
          : <DispatchEditor scopeSessionId={parentSessionId} language={language} snapshot={snapshot} onClose={() => setEditor(null)} onSave={() => { setEditor(null); refresh(); }} />}</>}
      </>}
      {receipt && <p role="status" className="project-receipt">{receipt}</p>}
    </div>
  </div>;
}
