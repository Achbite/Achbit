import { TeamGraphPanel } from './TeamGraph';
import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { AttemptControls } from './AttemptControls';
import { HumanBlockers } from './HumanBlockers';
import { incidentAnchor, presentAssignment } from './attemptPresentation';
import { FileApprovalNotices } from './MemberFileApproval';
import { NativeDecisionNotices } from './NativeMemberDecision';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import React, { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import type { CollaborationEvent, CollaborationMember, CollaborationSnapshot } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, DisclosureSummary, IconButton, PanelHeader, UiIcon } from '../../ui-components';
import { useBusHistory } from './useBusHistory';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { useSessionStatuses } from '../../state/useSessionStatuses';
import { SessionRunStatus } from '../local-agent/SessionRunStatus';
import { requestReader, type ProjectWorkTarget } from '../local-agent/readerState';
import { ClassicTeamEditor } from './ClassicTeamEditor';
import { DispatchEditor, MemberEditor, dispatchTargets } from './ProjectEditors';
import { ProjectTasks } from './ProjectTasks';
import { collaborationRoute, memberActivity, projectAttention, projectRoster, projectText, reportingTree, type ReportingNode, useProject, waitReference } from './projectView';
import { TeamSettingsButton } from './TeamSettingsButton';
import { EvidenceRequests, MessageReviewHistory } from './ProjectGovernance';
import { MemberModelControl } from './MemberModelControl';
import { ProjectBus } from './ProjectBus';
import { MemberHistoryPage } from './MemberHistoryPage';
import './collaboration.css';
import './projectPanel.css';

type Tr = ReturnType<typeof projectText>;
type AttemptTarget = NonNullable<ProjectWorkTarget['attempt']>;
type Editor = { kind: 'member'; initial: CollaborationMember } | { kind: 'dispatch'; memberId?: string } | { kind: 'classic' };

function emptyMember(): CollaborationMember {
  return { id: crypto.randomUUID(), name: '', registrationId: '', contacts: [], subscriptions: [],
    canDelegate: false, canBroadcast: false, enabled: true, revision: 0 };
}

// A late membership update can remove a row after the reader has already returned focus.
function trackMemberLink(button: HTMLButtonElement | null) {
  if (!button) return;
  return () => {
    if (button.matches(':focus-visible')) button.closest('.project-session-members')?.querySelector('h3')?.focus();
  };
}

function SessionMembersPanel({ tr, count = 0, busy, addMember, configureClassic, lead, graph, children }: {
  tr: Tr; count?: number; busy?: boolean; addMember(): void; configureClassic(): void;
  lead?: { member: CollaborationMember; edit(): void }; graph?: {snapshot:CollaborationSnapshot; language:UiLanguage;refresh():void}; children: React.ReactNode;
}) {
  const [open,setOpen]=useState(false);
  const trigger=useRef<HTMLButtonElement>(null);
  return <section className="project-panel project-session-members" aria-busy={busy}>
    <PanelHeader>
      <h3 tabIndex={-1}>{tr('teamChart')} <small className="project-count">
        {lead ? tr('teamSize', { count }) : tr('memberCount', { n: count })}
      </small></h3>
      {graph && <Button size="compact" ref={trigger} aria-expanded={open} onClick={()=>setOpen(!open)}>{tr('graph.title')}</Button>}
      <Button size="compact" aria-label={tr('addFromTemplate')} title={tr('addFromTemplate')} disabled={busy} onClick={addMember}>
        <UiIcon name="plus" size={13}/>{tr('add')}
      </Button>
    </PanelHeader>
    {graph && open && <TeamGraphPanel {...graph} close={()=>{setOpen(false);trigger.current?.focus()}}/>}
    <div className="project-tree">
      <details className="project-team-actions project-coordinator">
        <DisclosureSummary>
          <span className="project-member-avatar"><UiIcon name="subagents" size={15}/></span>
          <strong>{lead?.member.name ?? tr('graph.lead')}</strong>
          <small>{tr('mainConversation')}</small>
        </DisclosureSummary>
        <div className="project-coordinator-settings">
          <p>{lead?.member.roleDescription || tr('coordinatorRole')}</p>
          <div className="project-actions">
            {lead && <Button size="compact" onClick={lead.edit}>
              <UiIcon name="settings" size={13}/>{tr('centerSettings')}
            </Button>}
          </div>
        </div>
      </details>
      <Button size="large" className="project-classic-entry" disabled={busy}
        onClick={configureClassic} data-enabled={!!lead?.member.classicTeam}>
        {tr('classicSetup')}<UiIcon name="chevronRight" size={12}/>
      </Button>
      {children}
    </div>
  </section>;
}

function SessionMembers({ snapshot, language, sessionId, read, refresh, openEditor }: {
  snapshot: CollaborationSnapshot; language: UiLanguage; sessionId: string;
  read(id: string): void; refresh(): void; openEditor(value: Editor): void;
}) {
  const tr = projectText(language);
  const statuses = useSessionStatuses();
  const [expanded, setExpanded] = useState<string>();
  const { lead, members } = projectRoster(snapshot, sessionId);
  members.sort((a, b) => a.name.localeCompare(b.name, language));
  const targets = new Set(dispatchTargets(snapshot, sessionId));
  const name = (id: string) => snapshot.members.find(row => row.id === id)?.name ?? id;
  const edit = (member: CollaborationMember) => openEditor({kind:'member', initial:{...member}});

  function renderBranches(nodes: ReportingNode[]) {
    return <ul>{nodes.map(({member, children}) => {
      const activity = memberActivity(member.enabled, (snapshot.waiting ?? []).some(wait => wait.memberId === member.id),
        member.sessionId ? statuses[member.sessionId]?.run : null, snapshot.tasks.filter(t => t.memberId === member.id));
      return <li key={member.id}>
        <MemberRow member={member} snapshot={snapshot} language={language} activity={activity}
          expanded={expanded === member.id} toggle={() => setExpanded(expanded === member.id ? undefined : member.id)}
          edit={() => edit(member)} refresh={refresh} read={() => read(member.id)} name={name}
          dispatch={targets.has(member) ? () => openEditor({kind:'dispatch', memberId:member.id}) : undefined}/>
        {children.length > 0 && renderBranches(children)}
      </li>;
    })}</ul>;
  }
  return <SessionMembersPanel tr={tr} count={members.length}
      graph={lead && members.length>0 ? {snapshot,language,refresh} : undefined}
      lead={lead ? {member: lead, edit: () => edit(lead)} : undefined}
      addMember={() => openEditor({kind:'member', initial:emptyMember()})}
      configureClassic={() => openEditor({kind:'classic'})}>
      {!!members.length && renderBranches(reportingTree(members))}
      {!!snapshot.retiredMembers?.length && <details className="project-team-actions">
        <DisclosureSummary>{tr('retiredMembers')}</DisclosureSummary>
        {snapshot.retiredMembers.map(row => <Button key={row.id} size="compact" onClick={() => read(row.id)}>{row.name}</Button>)}
      </details>}
    </SessionMembersPanel>;
}

function MemberRow({ member, activity, snapshot, language, edit, refresh, read, name, expanded, toggle, dispatch }: {
  member: CollaborationMember; activity: ReturnType<typeof memberActivity>; snapshot: CollaborationSnapshot;
  language: UiLanguage; edit(): void; refresh(): void; read(): void; name(id:string): string;
  expanded: boolean; toggle(): void; dispatch?: () => void;
}) {
  const tr = projectText(language);
  const [modelOpen, setModelOpen] = useState(false);
  useEffect(() => { if (!expanded) setModelOpen(false); }, [expanded]);
  const statusId = useId();
  const detailsId = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const modelTrigger = useRef<HTMLButtonElement>(null);
  const history = tr('memberHistory.open', {name:member.name});
  return <div className="project-member" onKeyDown={event => {
    if (expanded && event.key === 'Escape' && !event.defaultPrevented && !event.nativeEvent.isComposing &&
        !event.repeat && !document.querySelector('dialog[open]') &&
        !(event.target as Element).matches('input, textarea, select, [contenteditable="true"]')) {
      event.preventDefault();
      if (modelOpen) { setModelOpen(false); modelTrigger.current?.focus({preventScroll:true}); return; }
      toggle();
      trigger.current?.focus({preventScroll:true});
    }
  }}>
    <div className="project-member-row">
      <Button ref={trigger} className="project-member-link" size="compact" data-member-details={member.id}
        aria-expanded={expanded} aria-controls={expanded ? detailsId : undefined} aria-describedby={statusId}
        aria-label={tr('memberDetails', {name: member.name})} onClick={() => { setModelOpen(false); toggle(); }}>
        <UiIcon name={expanded ? 'chevronDown' : 'chevronRight'} size={12}/>
        <span className="project-member-avatar" aria-hidden="true">{Array.from(member.name.trim())[0]?.toLocaleUpperCase(language)}</span>
        <strong className="project-member-name" title={member.name}>{member.name}</strong>
        {activity.kind === 'session' ? <SessionRunStatus id={statusId} language={language} run={activity.run}/> :
          <small id={statusId} className="project-status" data-status={activity.status}>{tr(activity.status)}</small>}
      </Button>
      <IconButton ref={trackMemberLink} icon="message" size="compact" data-history-member={member.id}
        aria-label={history} title={history} aria-describedby={statusId} onClick={read}/>
    </div>
    {expanded && <div className="project-member-body" id={detailsId}>
      {member.roleDescription && <p className="project-member-purpose">{member.roleDescription}</p>}
      <MemberModelControl member={member} snapshot={snapshot} language={language} onSave={refresh}
        summary={{ open: modelOpen, trigger: modelTrigger, toggle: () => setModelOpen(!modelOpen), manager: member.managerId ? name(member.managerId) : tr('mainConversation'),
          contacts: member.contacts.map(name).join(language === 'zh-CN' ? '、' : ', ') }}/>
      {modelOpen && <div className="project-member-options">
        <MemberModelControl member={member} snapshot={snapshot} language={language} onSave={refresh}/>
      </div>}
      <div className="project-actions project-member-actions">
        <Button size="compact" variant="secondary" disabled={!dispatch} data-dispatch-member={member.id}
          aria-label={tr('dispatchTo',{name:member.name})} onClick={dispatch}><UiIcon name="plus" size={13}/>{tr('dispatch')}</Button>
        <Button size="compact" onClick={read}>{tr('viewSession')}<UiIcon name="chevronRight" size={12}/></Button>
        <Button size="compact" data-edit-member={member.id} onClick={edit}>
          <UiIcon name="compose" size={13}/>{tr('memberSettings')}
        </Button>
      </div>
    </div>}
  </div>;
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

export type ProjectSetupAction = 'member' | 'classic';

type ProjectWorkspaceProps = {
  project: ProjectWorkTarget; parentSessionId: string; language: UiLanguage; active: boolean; onClose?(): void;
  onNavigate?(target: ProjectWorkTarget): void;
  initialSetup?: ProjectSetupAction;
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
    renderAttemptControls={(task,attempt)=><AttemptControls key={attempt.id} projectId={project.projectId} scopeSessionId={parentSessionId} task={task} attempt={attempt}
      language={language} active={active} snapshot={snapshot} refresh={refresh} open={open} />}/>
    {missing && <p role="alert">{tr('memberHistory.missingAttempt')}</p>}</>;
}

export function DraftProjectWorkspace({ projectId, language, onClose, onSetup }: {
  projectId: string; language: UiLanguage; onClose(): void; onSetup(action: ProjectSetupAction): void;
}) {
  const tr = projectText(language);
  const name = useLocalAgentStore(s => s.catalog.projects.find(p => p.id === projectId)?.title);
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
        <div><h2>{tr('project')}</h2>{name && <small>{name}</small>}</div>
        <TeamSettingsButton language={language} projectId={projectId} sessionId={null} />
      </PanelHeader>
      <SessionMembersPanel tr={tr} busy={busy} addMember={() => void openSetup('member')} configureClassic={() => void openSetup('classic')}>
        {error && <CollaborationErrorNotice language={language} error={error}/>}
      </SessionMembersPanel>
    </div>
  </div>;
}

export function ProjectWorkspace(props: ProjectWorkspaceProps) {
  const {parentSessionId}=props;
  const projectId=useLocalAgentStore(state=>collaborationRoute(parentSessionId,
    state.catalog.sessions.find(session=>session.id===parentSessionId),props.project.projectId,state.catalogStatus==='ready' ? state.catalog.projects : undefined));
  // A persisted reader target keeps its member and attempt when the parent changes project.
  const project={...props.project,projectId};
  if (project.memberId || project.attempt) return <ProjectMemberReader key={JSON.stringify([parentSessionId,project.projectId,project.memberId])} {...props} project={project}/>;
  return <ProjectWorkOverview key={JSON.stringify([parentSessionId,project.projectId])} {...props} project={project}/>;
}
function ProjectWorkOverview({ project, parentSessionId, language, active, onClose, onNavigate, initialSetup }: ProjectWorkspaceProps) {
  const { projectId } = project;
  const placement = onNavigate ? 'rail' : 'reader';
  const identity = useUiOwner('collaboration.project', undefined, { projectId, placement });
  const tr = projectText(language);
  const projectName = useLocalAgentStore(s => s.catalog.projects.find(p => p.id === projectId)?.title
    ?? s.catalog.sessions.find(session => session.id === parentSessionId)?.title ?? tr('project'));
  const { owner, snapshot, error, refresh } = useProject(projectId, active, parentSessionId);
  const scope = {projectId, scopeSessionId: parentSessionId};
  const history = useBusHistory(owner, scope, snapshot, active);
  const { events } = history;
  const [editor, setEditor] = useState<Editor | null>(() => {
    if (initialSetup === 'member') return { kind: 'member', initial: emptyMember() };
    if (initialSetup === 'classic') return { kind: 'classic' };
    return null;
  });
  const [receipt, setReceipt] = useState('');
  const head = useRef<HTMLHeadingElement>(null);
  const workspace = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (active && !workspace.current?.contains(document.activeElement)) head.current?.focus({ preventScroll: true });
  }, [active]);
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
      if (!onClose) return;
      event.preventDefault();
      onClose();
    };
    window.addEventListener('keydown', backOnEscape);
    return () => window.removeEventListener('keydown', backOnEscape);
  }, [active, onClose]);
  const attention = snapshot ? projectAttention(snapshot) : null;
  const name = (id: string) => snapshot?.members.find(m => m.id === id)?.name ?? id;
  return <div ref={workspace} className="project-work project-workspace" onClickCapture={event=>{
    readerTrigger.current=event.target instanceof Element ? event.target.closest<HTMLElement>('button') : null;
  }}>
    <div className="project-overview">
      <PanelHeader className="project-rail-heading">
        {onClose && <IconButton {...identity.action('close', 'click')} size="compact" onClick={onClose} aria-label={tr('backChat')}
          aria-keyshortcuts="Escape" title={tr('backChat') + ' (Esc)'} className="project-return-arrow" icon="arrowUp" />}
        <div><h2 ref={head} tabIndex={-1}>{tr('project')}</h2><small>{projectName}</small></div>
        <TeamSettingsButton language={language} projectId={projectId} sessionId={parentSessionId} />
        {snapshot && <Button size="compact" variant="primary" disabled={!dispatchTargets(snapshot,parentSessionId).length}
          data-project-dispatch onClick={()=>setEditor({kind:'dispatch'})}><UiIcon name="plus" size={13}/>{tr('dispatch')}</Button>}

      </PanelHeader>
      {error && <CollaborationErrorNotice language={language} error={error} onRetry={refresh}/>}
      {!snapshot && !error && <p role="status">{tr('loading')}</p>}
      {snapshot && <>
        <FileApprovalNotices rows={snapshot.pendingFileApprovals ?? []} name={name} open={open} language={language}/>
        <HumanBlockers snapshot={snapshot} language={language} open={open}/>
        <NativeDecisionNotices snapshot={snapshot} scopeSessionId={parentSessionId} active={active} language={language} open={open}/>
        <EvidenceRequests key={projectId} snapshot={snapshot} language={language} refresh={refresh} openAttempt={open}/>
        {attention && (attention.incidents.length > 0 || attention.reviews.length > 0 || attention.waiting.length > 0 || attention.memberWaits.length > 0) && <section className="project-panel project-attention">
          <h3><UiIcon name="activity" size={15}/>{tr('attention')}</h3>
          {attention.incidents.length > 0 && <details className="project-incidents"><DisclosureSummary><i data-status="pending" />{tr('supervision')} <b>{attention.incidents.length}</b></DisclosureSummary>
            {attention.incidents.map(({ task, attempt, supervision, stage }) => <Button {...identity.action('incident', 'click', { taskId: task.id, attemptId: attempt.id })}
              size="compact" key={attempt.id} title={presentAssignment(task,language).heading} onClick={() => open({ taskId: task.id, attemptId: attempt.id, anchor:incidentAnchor(attempt) })}>
              {name(task.memberId)}{supervision.ownerId && ' → ' + name(supervision.ownerId)} · {tr('supervision.' + stage)}</Button>)}</details>}
          {attention.reviews.length > 0 && <details open><DisclosureSummary><i data-status="pending" />{tr('review.pending')} <b>{attention.reviews.length}</b></DisclosureSummary>
            {attention.reviews.map(({ task, attempt }) => <Button size="compact" key={attempt.id} onClick={() => open({ taskId: task.id, attemptId: attempt.id, anchor:'review' })}>
              {name(task.memberId)} · <span className="project-work-title">{presentAssignment(task,language).heading}</span><small>{tr('viewDelivery')}</small></Button>)}</details>}
          {(attention.waiting.length > 0 || attention.memberWaits.length > 0) && <details><DisclosureSummary><i data-status="waiting" />{tr('waiting')} <b>{attention.waiting.length + attention.memberWaits.length}</b></DisclosureSummary>
            {attention.waiting.map(({ task, attempt }) => <WaitRow key={attempt.id} snapshot={snapshot} events={events} memberId={task.memberId}
              replyTo={attempt.replyTo} tr={tr} openAttempt={() => open({ taskId: task.id, attemptId: attempt.id })} />)}
            {attention.memberWaits.map(wait => <WaitRow key={wait.requestId} snapshot={snapshot} events={events} memberId={wait.memberId} replyTo={wait.replyTo} tr={tr} />)}</details>}
        </section>}
        <SessionMembers snapshot={snapshot} language={language} sessionId={parentSessionId}
          refresh={refresh} openEditor={setEditor} read={readMember}/>
        <ProjectTasks snapshot={snapshot} language={language} open={open}/>
        <ProjectBus active={active} scope={scope} throughSequence={snapshot.throughSequence} events={events} total={snapshot.busEventCount}
          members={snapshot.members} tasks={snapshot.tasks} language={language} name={name} inspect={readMember}
          open={open} earlier={history.more} loading={history.loading} loadEarlier={history.loadEarlier} historyError={history.error}/>
        <MessageReviewHistory snapshot={snapshot} language={language} openAttempt={(taskId, attemptId) => open({taskId, attemptId})}/>
        {editor && <>{editor.kind === 'member' ? <MemberEditor language={language} snapshot={snapshot} initial={editor.initial} onClose={() => setEditor(null)} onSave={() => { setEditor(null); refresh(); }}/>
          : editor.kind === 'classic' ? <ClassicTeamEditor language={language} snapshot={snapshot} onClose={() => setEditor(null)} onSave={() => { setEditor(null); refresh(); }}/>
          : <DispatchEditor initialMemberId={editor.memberId} scopeSessionId={parentSessionId} language={language} snapshot={snapshot} onClose={() => setEditor(null)} onSave={() => { setEditor(null); refresh(); }} />}</>}
      </>}
      {receipt && <p role="status" className="project-receipt">{receipt}</p>}
    </div>
  </div>;
}
