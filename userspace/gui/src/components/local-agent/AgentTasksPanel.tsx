import { InputSend } from './InputSend';
import { ReaderMessage } from './ReaderMessage';
import { AgentReaderBody } from './AgentReaderBody';
import { ReaderProcessRows } from './ConversationProcess';
import { conversationDisplay } from './conversationDisplay';
import { ReaderInteractionAnswer } from './InteractionReplyQuote';
import { ConversationBodyLinkScope, useConversationBodyLinks } from './useConversationBodyLinks';
import { useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { CONVERSATION_COMMAND_VERSION, type AgentChildProjection, type AgentTaskProjection,
  type PlanResponse, type SessionProjection, type ShellAuthorizationScope, type UserSettings } from '@achbit/protocol';
import { localizedError, t, type UiLanguage } from '../../i18n';
import { MarkdownContent, MarkdownInline, ReadingMarkdown } from './BufferedMarkdown';
import { ComposerDecisionPanels, ComposerQuestionPrompt } from './ComposerDecisionPanels';
import { submitReplyOnEnter } from './replyKeyboard';
import { observeComposerTextareaWidth, resizeComposerTextarea } from './conversationComposerBoundary';
import { IconButton, Button, DisclosureSummary } from '../../ui-components';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { ConversationSessionScope } from './ConversationSessionScope';
import { InteractionCard } from './InteractionCard';
import { PlanCardContent } from './PlanCard';
import { planScopeAddition } from './planReview';
import { pendingChildApproval, useAgentChildConversation } from './useAgentChildConversation';
import { selectPendingApproval, isAutomaticApproval } from './composerDecisions';
import { FileChanges, roundChangeActivities } from './FileChanges';
import { ArtifactLinks } from './ArtifactLinks';
import { requestWorkspacePreview, type AgentReaderTarget } from './readerState';
import { AgentNavigationScope, requestAgentOverview } from './agentNavigation';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { useAutoDismiss } from '../shared/useAutoDismiss';
import { projectionItems, assistantDraftItems, conversationRounds, isConversationProcessRow, type ConversationRow } from './conversationItems';
import { ToolActivityGroup } from './ToolActivityDetails';
import PlanCard from './PlanCard';
import { PlanPreviewCard } from './PlanPreviewCard';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { useConversationHost } from './ConversationHost';
import { AgentOverviewList, agentMemberStatus, agentMemberStatusKey } from './AgentOverview';
import { memberReadingPreview } from '../collaboration/MemberReadingSection';
import './agentTasksPanel.css';

/** Read the selected child's actual parent projection, including for nested navigation. */
export function AgentConversationPage({ target, language, active, onReturnToConversation }: {
  target: AgentReaderTarget; language: UiLanguage; active: boolean; onReturnToConversation():void;
}) {
  const root = useLocalAgentStore(state => state.projection);
  const main = root?.sessionId === target.parentSessionId ? root : null;
  const parent = useAgentChildConversation(target.parentSessionId, Boolean(active && root && !main));
  const projection = main ?? parent.projection;
  if (projection && !main && (!root || projection.agentContext?.ownerSessionId !== (root.agentContext?.ownerSessionId ?? root.sessionId))) {
    return <p role="alert" className="agent-tasks__error">{t(language,'collaboration.memberHistory.missingAttempt')}</p>;
  }
  if (!projection) return <div className="agent-tasks__child-body">
    {parent.readError ? <div role="alert" className="agent-tasks__error"><p>{parent.readError}</p>
      <button type="button" onClick={() => void parent.refresh()}>{t(language, 'agent.team.refresh')}</button></div>
      : <p role="status">{t(language, 'agent.team.loading')}</p>}
  </div>;
  if (!target.agentSessionId) return <AgentOverviewList projection={projection} language={language} />;
  return <AgentTasksPanel projection={projection} language={language} visible={active}
    selectedSessionId={target.agentSessionId} entryId={target.entryId}
    onBack={target.returnToConversation ? onReturnToConversation : () => requestAgentOverview(target.parentSessionId)} />;
}

export function AgentTasksPanel({ projection, language, visible = true, selectedSessionId, entryId = '', onBack = () => {} }: {
  projection: SessionProjection; language: UiLanguage; visible?: boolean;
  selectedSessionId?: string; entryId?: string; onBack?(): void;
}) {
  if (!selectedSessionId) return null;
  const tasks = (projection.agentTasks ?? []).filter(task => task.agentSessionId === selectedSessionId);
  const instance = projection.agentChildren?.find(child => child.agentSessionId === selectedSessionId);
  const pending = projection.pendingAgentDecisions?.find(decision => decision.agentSessionId === selectedSessionId);
  if (!instance && !tasks.length && !pending) return <p role="alert" className="agent-tasks__error"
    title={'agent_child_not_found:' + selectedSessionId}>{t(language, 'error.agent_child_not_found')} <code>{selectedSessionId}</code></p>;
  return <AgentChildView key={selectedSessionId} sessionId={selectedSessionId} tasks={tasks} instance={instance}
    displayName={pending?.displayName} parentNeedsInput={Boolean(pending)} language={language} expanded={visible} entryId={entryId} onBack={onBack} />;
}

function AgentChildView({ sessionId, tasks, instance, displayName, parentNeedsInput, language, expanded, entryId, onBack }: {
  sessionId: string; tasks: AgentTaskProjection[]; instance?: AgentChildProjection; language: UiLanguage;
  displayName?: string; parentNeedsInput: boolean; expanded: boolean; entryId: string; onBack(): void;
}) {
  const decision = useRef<HTMLDivElement>(null);
  const child = useAgentChildConversation(sessionId, expanded);
  const projection = child.projection;
  const [linkError, setLinkError] = useState<string | null>(null);
  const bodyLinks = useConversationBodyLinks(projection, language, setLinkError, true);
  const name = instance?.displayName ?? tasks[0]?.displayName ?? displayName!;
  const pendingKey = agentDecisionKey(projection);
  const status = projection?.run?.status === 'releaseFailed' ? 'indeterminate'
    : agentMemberStatus(tasks.at(-1), instance, Boolean(pendingKey) || parentNeedsInput);
  useLayoutEffect(() => {
    const target = decision.current;
    const container = target?.closest<HTMLElement>('.agent-tasks__child-body');
    if (!expanded || !pendingKey || !container || !target) return;
    container.scrollTop += target.getBoundingClientRect().top - container.getBoundingClientRect().top - 12;
    if (!container.contains(document.activeElement)) container.focus({preventScroll:true});
  }, [expanded, pendingKey, entryId]);
  return <ConversationBodyLinkScope.Provider value={bodyLinks.open}><ConversationSessionScope.Provider value={sessionId}><AgentNavigationScope sessionId={sessionId} tasks={projection?.agentTasks} activities={projection?.activities} pendingDecisions={projection?.pendingAgentDecisions}>
    <section hidden={!expanded} className="agent-tasks__page" aria-label={t(language, 'agent.page.title')} onKeyDown={event => {
      if (event.key === 'Escape' && !event.defaultPrevented && !event.nativeEvent.isComposing && !event.repeat) {
        event.preventDefault(); event.stopPropagation(); onBack();
      }
    }}>
      <AgentPageInformation name={name} sessionId={sessionId} projection={projection} language={language} onBack={onBack}
        status={t(language, agentMemberStatusKey(status))} />
      <AgentReaderBody viewKey={JSON.stringify([sessionId,entryId])} active={expanded} ready={!!projection || !!child.readError}
        addressed={!!pendingKey} language={language}>
          {bodyLinks.selection}
          {linkError && <p role="alert" className="agent-tasks__error">{linkError}</p>}
        {child.readError && <div role="alert" className="agent-tasks__error"><p>{child.readError}</p>
          <button type="button" onClick={() => void child.refresh()}>{t(language, 'agent.team.refresh')}</button></div>}
        {child.commandError && <p role="alert" className="agent-tasks__error">{child.commandError}</p>}
        {!projection && !child.readError && <p role="status">{t(language, 'agent.team.loading')}</p>}
        {projection && expanded && <>
          <AgentConversationHistory projection={projection} language={language} tasks={tasks} expanded />
          <ArtifactLinks location="agent" artifacts={projection.artifacts} />
          <div ref={decision}><ChildDecisions key={`${projection.pendingPlan?.planId ?? ''}:${projection.pendingPlan?.revision ?? ''}`}
            child={child} projection={projection} language={language} /></div>
          {projection.terminalError && <p role="alert" className="agent-tasks__error" title={projection.terminalError.message}>{localizedError(language, projection.terminalError.message, projection.terminalError.code)}</p>}
        </>}
      </AgentReaderBody>
    </section>
  </AgentNavigationScope></ConversationSessionScope.Provider></ConversationBodyLinkScope.Provider>;
}

export function AgentPageInformation({ name, sessionId, projection, language, onBack, status }: {
  name: string; sessionId: string; projection: SessionProjection | null; language: UiLanguage; onBack?(): void; status?: string;
}) {
  const host = useConversationHost();
  const [copied, setCopied] = useState<{ key: string; sessionId: string } | null>(null);
  useAutoDismiss(copied, () => setCopied(null), 1500);
  const [copyError, setCopyError] = useState<string | null>(null);
  const model = projection?.agentContext?.model;
  const effort = projection?.run?.reasoningEffort ?? model?.reasoningEffort;
  const thinking = projection?.run?.thinking ?? model?.thinking;
  const modelDetails = model ? `${t(language, 'agent.page.profile')}: ${model.profileId}\n${t(language, 'agent.page.contextWindow')}: ${model.parameters.contextWindowTokens.toLocaleString(language)}\n${t(language, 'agent.page.maxOutput')}: ${model.parameters.maxOutputTokens.toLocaleString(language)}` : undefined;
  const copy = async (key: string, text: string) => {
    try { await host.copyText(text); setCopied({ key, sessionId }); setCopyError(null); }
    catch (error) { setCopyError(error instanceof Error ? error.message : String(error)); }
  };
  const modelName = model?.model ?? t(language, projection ? 'agent.page.unavailable' : 'agent.team.loading');
  return <>
    <div className="document-preview__toolbar native-browser-address agent-tasks__toolbar" aria-label={t(language, 'agent.page.information')}>
      <IconButton icon="chevronLeft" className="reader-icon-button" onClick={onBack} aria-label={t(language, 'agent.page.back')} />
      <AchbitShellIcon name="subagents" />
      <div className="agent-tasks__identity">
        {([['name', name], ['id', sessionId]] as const).map(([key, value]) => <button key={key} type="button" className={`agent-tasks__identity-${key}`}
          onClick={() => void copy(key, value)} aria-label={t(language, copied?.sessionId === sessionId && copied.key === key ? 'agent.message.copied' : `agent.page.copy${key === 'name' ? 'Name' : 'Id'}`)}
          title={`${t(language, `agent.page.${key}`)}: ${value}${status ? ` · ${status}` : ''}`}><span>{value}</span></button>)}
      </div>
      {status && <small className="agent-tasks__member-status">{status}</small>}
      <div className="agent-tasks__model" title={modelDetails} aria-label={t(language, 'agent.page.model')}>
        <span>{modelName}</span>
        {effort && <small title={t(language, 'settings.llm.reasoningEffort')}> · {t(language, `settings.llm.effort.${effort}`)}</small>}
        {thinking && <small title={t(language, 'agent.page.thinking')}> · {t(language, `settings.common.${thinking}`)}</small>}
      </div>
    </div>
    {copyError && <p role="alert" className="agent-tasks__error">{copyError}</p>}
  </>;
}

/** Stable identity keeps ordinary polling from repeatedly moving the reader's scroll position. */
export function agentDecisionKey(projection: SessionProjection | null): string | null {
  if (!projection) return null;
  const plan = projection.pendingPlan;
  const approval = selectPendingApproval(projection);
  const pending = [
    ...(plan ? [`plan:${plan.planId}:${plan.revision}`] : []),
    ...projection.interactions.filter(item => item.status === 'pending').map(item => `interaction:${item.interactionId}`),
    ...(approval ? [`approval:${approval.approvalId}`] : []),
  ];
  return pending.length ? pending.join('|') : null;
}

/** Child history consumes the same canonical rows and activity/Plan components as the main view. */
export function AgentConversationHistory({ projection, language, expanded, tasks, recentRoundLimit }: {
  projection: SessionProjection; language: UiLanguage; expanded: boolean; tasks?: AgentTaskProjection[]; recentRoundLimit?: number;
}) {
  const [earlierShown,setEarlierShown] = useState(0);
  if (!expanded) return null;
  const openResource = (workspaceId: string, path: string) => requestWorkspacePreview(projection.sessionId, workspaceId, path);
  const rounds = conversationRounds(projectionItems(projection), assistantDraftItems(projection.assistantDraft), projection.run?.runId);
  const settled = conversationDisplay(projection).displaySettledRunIds;
  const timings = new Map(projection.runTimings?.map(timing => [timing.runId, timing.responseElapsedMs]));
  const assigned = new Map(tasks?.filter(task => task.childRunId).map(task => [task.childRunId, task]));
  const assignmentInputIds = new Set((projection.tokenUsageHistory ?? []).filter(run => assigned.has(run.runId)).map(run => run.inputMessageId));
  const taskIds = new Set(tasks?.map(task => task.taskId));
  const assignmentCommands = new Set(tasks?.map(task => 'agent-input:' + task.taskId));
  const renderRow = ({ key, item, draft }: ConversationRow) => {
      if (item?.type === 'toolGroup' || draft?.type === 'providerHostedGroup') {
        const group = item?.type === 'toolGroup' ? item : undefined;
        return <ToolActivityGroup run={projection.run} key={key} activities={group?.values ?? []} hostedKeys={group?.hostedKeys} batchConflicts={group?.batchConflicts}
          hostedDraft={draft?.type === 'providerHostedGroup' ? draft : undefined} artifacts={projection.artifacts} language={language} onExpand={() => {}}
          pendingApprovals={projection.pendingApprovals} pendingApproval={projection.pendingApproval} reviewingApproval={isAutomaticApproval(projection.pendingApproval, projection.run)} onOpenWorkspaceResource={openResource} />;
      }
      if (!item) return draft?.type === 'text'
        ? <ReaderMessage key={key} author="assistant"><MarkdownContent streaming>{draft.block.displayContent ?? draft.block.content}</MarkdownContent></ReaderMessage>
        : draft?.type === 'planPreview' ? <PlanPreviewCard key={key} preview={draft.value} language={language} /> : null;
      if (item.type === 'reasoning') return null; // This compact view does not request reasoning history.
      if (item.type === 'plan') return <PlanCard key={key} plan={item.value} active={false} language={language} workspaceBindings={projection.workspaceBindings} />;
      if (item.type === 'interaction') return <InteractionCard key={key} interaction={item.value} language={language} disabled />;
      if (item.type === 'message' && (item.value.assignmentTaskId && taskIds.has(item.value.assignmentTaskId)
        || assignmentInputIds.has(item.value.messageId)
        || !!item.value.commandId && assignmentCommands.has(item.value.commandId))) return null;
      const message = item.type==='message' ? item.value : undefined;
      const role = message?.role ?? 'assistant';
      const human = role==='user' && !!message?.commandId && !message.assignmentTaskId && !message.commandId.startsWith('agent-input:');
      const author = human ? 'human' : role==='assistant' ? 'assistant' : 'input';
      const speaker = human ? t(language,'agent.history.user') : role==='assistant' ? undefined :
        message?.assignmentTaskId ? t(language,'agent.team.input') : role==='user'
          ? t(language,'collaboration.activity.role.user') : t(language,'agent.history.'+role);
      return <ReaderMessage key={key} author={author} name={speaker} itemId={message?.messageId ?? (item.type === 'narrative' ? item.value.narrativeId : undefined)}>
        {message?.replyToInteraction && role === 'user' ? <ReaderInteractionAnswer sessionId={projection.sessionId} message={message}
          interactions={projection.interactions} language={language}/> : <MarkdownContent>{item.value.displayContent ?? item.value.content}</MarkdownContent>}
      </ReaderMessage>;
    };
  const rows = (round: typeof rounds[number], retainedFinal = false) => <ReaderProcessRows rows={round.rows} sessionId={projection.sessionId} language={language}
    renderRow={renderRow} processFor={row => (retainedFinal || settled.has(round.runId)) && isConversationProcessRow(row) && row.item?.type !== 'reasoning'
      && !(row.item?.type === 'interaction' && row.item.value.status === 'pending')
      && !(row.item?.type === 'plan' && row.item.value.planId === projection.pendingPlan?.planId && row.item.value.revision === projection.pendingPlan.revision)
      ? {id: round.runId, elapsedMs: timings.get(round.runId)} : undefined}/>;

  const displayed = new Set(rounds.map(round => round.runId));
  const pageSize=recentRoundLimit ?? rounds.length;
  const start=Math.max(0,rounds.length-pageSize-earlierShown);
  const visibleRounds=rounds.slice(start);
  return <div className="agent-tasks__conversation">
    {start>0 && <Button size="compact" onClick={()=>setEarlierShown(n=>n+pageSize)}>
      {t(language,'collaboration.memberReading.earlierRounds',{n:Math.min(start,pageSize)})}
    </Button>}
    {visibleRounds.map((round,index) => {
      const task = assigned.get(round.runId);
      if (recentRoundLimit) {
        const input=round.rows.find(row=>row.item?.type==='message' && row.item.value.role==='user')?.item;
        const title=input?.type==='message' ? memberReadingPreview(input.value.displayContent ?? input.value.content) : '';
        return <MemberConversationRound key={round.key} label={t(language,'collaboration.memberReading.round',{n:start+index+1})}
          title={title} latest={round===rounds.at(-1)} render={()=>rows(round)}/>;
      }
      if (!task) return <div key={round.key} className="agent-tasks__round">{rows(round)}</div>;
      const retainedFinal = task.status === 'completed'
        && (round.runId !== projection.run?.runId || projection.run.status === 'completed' && !projection.assistantDraft)
        && !round.rows.some(row => row.item?.type === 'message' && row.item.value.role === 'assistant'
          && (!task.result?.finalMessageId || row.item.value.messageId === task.result.finalMessageId)) ? task.result?.content : undefined;
      return <AgentAssignment key={round.key} task={task} language={language} current={task === tasks?.at(-1)}>
        {rows(round, Boolean(retainedFinal))}
        {retainedFinal && <ReaderMessage author="assistant" itemId={task.result?.finalMessageId}>
          <MarkdownContent>{retainedFinal}</MarkdownContent></ReaderMessage>}
      </AgentAssignment>;
    })}
    {tasks?.filter(task => !task.childRunId || !displayed.has(task.childRunId)).map(task =>
      <AgentAssignment key={task.taskId} task={task} language={language} current={task === tasks.at(-1)}>
        {task.result?.content && <ReaderMessage author="assistant" itemId={task.result.finalMessageId}>
          <MarkdownContent>{task.result.content}</MarkdownContent></ReaderMessage>}
      </AgentAssignment>)}
    {tasks && !tasks.length && !rounds.length && <p>{t(language, 'collaboration.memberHistory.empty')}</p>}
    {projection.fileChangeRounds?.filter(change=>!recentRoundLimit || visibleRounds.some(round=>round.runId===change.runId)).map(round => <FileChanges key={round.runId} activities={roundChangeActivities(projection, round.runId)} />)}
  </div>;
}

function MemberConversationRound({label,title,latest,render}:{label:string;title:string;latest:boolean;render():ReactNode}) {
  const [open,setOpen]=useState(latest);
  return <details className="member-reading-round" open={open} onToggle={event=>{
    if(event.target===event.currentTarget) setOpen(event.currentTarget.open);
  }}>
    <DisclosureSummary><small>{label}</small>{title && <span>{title}</span>}</DisclosureSummary>
    {open && <div className="agent-tasks__round">{render()}</div>}
  </details>;
}

function AgentAssignment({ task, language, current, children }: { task: AgentTaskProjection; language: UiLanguage; current: boolean; children: ReactNode }) {
  const [open, setOpen] = useState(current || task.status === 'completed');
  const preview = !open && task.text ? memberReadingPreview(task.text, 120) : '';
  return <details className="project-history-task" open={open} onToggle={event => {
    if (event.target === event.currentTarget) setOpen(event.currentTarget.open);
  }}>
    <DisclosureSummary><strong>{preview ? <MarkdownInline>{preview}</MarkdownInline> : t(language, 'agent.team.input')}</strong>
      <small>{t(language, agentMemberStatusKey(task.status))}</small></DisclosureSummary>
    {open && task.text && <ReadingMarkdown text={task.text}/>}
    <div className="agent-tasks__round">{children}</div>
  </details>;
}

/** A forwarded control acts on one verified item; the Reader still shows the child's decision history. */
export type ChildReviewItem = { kind: 'plan'; plan: NonNullable<SessionProjection['pendingPlan']> }
  | { kind: 'approval'; approval: NonNullable<SessionProjection['pendingApproval']> }
  | { kind: 'interaction'; interaction: SessionProjection['interactions'][number] };

export function ChildDecisions({ child, projection, language, only, inComposer = false, draft, onDraftChange, onDefer }: {
  child: ReturnType<typeof useAgentChildConversation>; projection: SessionProjection; language: UiLanguage; only?: ChildReviewItem;
  inComposer?: boolean; draft?: string; onDraftChange?(value: string): void; onDefer?(): void;
}) {
  const [localRevision, setLocalRevision] = useState('');
  // The parent keys its draft by child, run, plan and revision. Deferring only closes this view.
  const revisionText = draft ?? localRevision;
  const setRevisionText = onDraftChange ?? setLocalRevision;
  const pendingPlan = only ? (only.kind === 'plan' ? only.plan : null) : projection.pendingPlan;
  const pendingApproval = only ? (only.kind === 'approval' ? selectPendingApproval(projection, only.approval) : null)
    : selectPendingApproval(projection) ?? (isAutomaticApproval(projection.pendingApproval, projection.run) ? projection.pendingApproval : null);
  const pending = projection.interactions.filter(item => item.status === 'pending');
  const routedQuestion = only?.kind === 'interaction' && projection.run?.runId === only.interaction.runId
    && (projection.run.status === 'running' || projection.run.status === 'waiting')
    ? pending.find(item => item.runId === only.interaction.runId && item.interactionId === only.interaction.interactionId) ?? null : null;
  const interactions = only ? (routedQuestion ? [routedQuestion] : []) : pending;
  const previousPlan = pendingPlan ? projection.plans.find(plan => plan.planId === pendingPlan.planId && plan.revision === pendingPlan.revision - 1) : undefined;
  const base = () => ({ schemaVersion: CONVERSATION_COMMAND_VERSION, commandId: `command:${crypto.randomUUID()}`, sessionId: projection.sessionId });
  const respondPlan = (response: PlanResponse) => {
    if (!pendingPlan) return Promise.reject(new Error('plan_response_missing'));
    return child.submit({ ...base(), type: 'plan.respond', runId: pendingPlan.runId,
      planId: pendingPlan.planId, revision: pendingPlan.revision, response });
  };
  const respondInteraction = (response: string, interactionId?: string) => {
    const interaction = interactions.find(item => item.interactionId === interactionId);
    if (!interaction) return Promise.reject(new Error('interaction_response_missing'));
    return child.submit({ ...base(), type: 'interaction.respond', runId: interaction.runId, interactionId: interaction.interactionId, response });
  };
  const respondApproval = (decision: 'allow' | 'deny', authorizationScope?: ShellAuthorizationScope) => {
    if (!pendingApproval) return Promise.reject(new Error('approval_response_missing'));
    return child.submit({ ...base(), type: 'approval.respond', runId: pendingApproval.runId, callId: pendingApproval.callId,
      approvalId: pendingApproval.approvalId, decision, ...(authorizationScope ? { authorizationScope } : {}) });
  };
  const setPermissions = (patches: UserSettings) => child.submit({ ...base(), type: 'session.permissions.set', patches });
  const disabled = child.submitting || Boolean(child.readError);
  const question = inComposer ? routedQuestion : null;
  const composer = {
    pendingPlan, pendingScopeAddition: pendingPlan ? planScopeAddition(previousPlan, pendingPlan) : null,
    pendingInteraction: question, pendingApproval, projection, submitting: disabled, respondInteraction, respondApproval,
    cancelRun: pendingApproval && pendingChildApproval(projection, pendingApproval, undefined, 'stop')
      ? () => child.submit({ ...base(), type: 'run.cancel', runId: pendingApproval.runId }, pendingApproval) : undefined,
    submitPlanDecision: async (response: Extract<PlanResponse, { kind: 'confirm' | 'cancel' }>) => {
      try { await respondPlan(response); } catch { /* Child command errors are shown by the owning view. */ }
    },
  };
  const panels = <ComposerDecisionPanels language={language} composer={composer} onSetPermissions={setPermissions} deferApprovalOnEscape={only?.kind === 'approval'} />;
  if (inComposer) {
    if (pendingApproval && only?.kind === 'approval') return <div className="local-agent__composer local-agent__composer--approval">{panels}</div>;
    if (!question) return null;
    return <>
      <ComposerQuestionPrompt language={language} composer={{ ...composer, conversationKey: projection.sessionId, interactionNavigation: null }} forwarded={{ onDefer }} />
      <ChildQuestionForm key={JSON.stringify([projection.sessionId, question.runId, question.interactionId])} sessionId={projection.sessionId}
        question={question} language={language} disabled={disabled} draft={draft} onDraftChange={onDraftChange} onAnswer={respondInteraction}>
        {panels}
      </ChildQuestionForm>
    </>;
  }
  return <div className="agent-tasks__decisions">
    {pendingPlan && <>
      {composer.pendingScopeAddition && <h4><MarkdownInline>{pendingPlan.title}</MarkdownInline></h4>}
      <PlanCardContent plan={pendingPlan} previousPlan={previousPlan} workspaceBindings={projection.workspaceBindings} language={language} />
    </>}
    {panels}
    {pendingPlan && <form className="agent-tasks__revision" onSubmit={event => {
      event.preventDefault();
      if (!disabled && revisionText.trim()) void respondPlan({ kind: 'requestRevision', text: revisionText.trim() }).catch(() => {});
    }}>
      <Button size="compact" disabled={disabled} onClick={() => void respondPlan({ kind: 'cancel' }).catch(() => {})}>{t(language, 'agent.plan.ignoreAndStop')}</Button>
      <div className="local-agent__feedback-input">
        <textarea aria-label={t(language, 'agent.team.revise')} placeholder={t(language, 'agent.team.revisePlaceholder')}
          value={revisionText} onChange={event => setRevisionText(event.target.value)} disabled={disabled} rows={1}
          onKeyDown={submitReplyOnEnter} />
        <InputSend disabled={disabled || !revisionText.trim()} aria-label={t(language, 'agent.team.revise')} />
      </div>
    </form>}
    {interactions.map(interaction => <InteractionCard
      key={interaction.interactionId} interaction={interaction} language={language} disabled={disabled} onRespond={respondInteraction} />)}
  </div>;
}

/** Question-specific form owner: no draft, submit or keyboard event is routed to the parent message input. */
function ChildQuestionForm({ sessionId, question, language, disabled, draft, onDraftChange, onAnswer, children }: {
  sessionId: string; question: SessionProjection['interactions'][number]; language: UiLanguage; disabled: boolean;
  draft?: string; onDraftChange?(text: string): void; onAnswer(text: string, id: string): Promise<unknown>; children: ReactNode;
}) {
  const identity = useUiOwner('composer.forwarded-answer', undefined, { sessionId, runId: question.runId, interactionId: question.interactionId });
  const [localDraft, setLocalDraft] = useState('');
  const value = draft ?? localDraft;
  const input = useRef<HTMLTextAreaElement>(null);
  const composing = useRef(false), commitFrame = useRef<number | null>(null);
  useLayoutEffect(() => () => { if (commitFrame.current !== null) cancelAnimationFrame(commitFrame.current); }, []);
  useLayoutEffect(() => {
    if (input.current) resizeComposerTextarea(input.current);
  }, [value, question.allowFreeform]);
  useLayoutEffect(() => observeComposerTextareaWidth(input.current), [question.allowFreeform]);
  const answer = (text: string) => {
    if (disabled || !question.allowFreeform || !text.trim() || composing.current || commitFrame.current !== null) return;
    // Only Session reconciliation consumes a routed draft. Keep it through failures and deferral.
    void onAnswer(text, question.interactionId).catch(() => {});
  };
  return <form className="local-agent__composer local-agent__composer--interaction" onSubmit={event => {
    event.preventDefault(); event.stopPropagation(); answer(value);
  }}>
    {children}
    {question.allowFreeform && <>
      <textarea {...identity.action('input', 'type')} ref={input} rows={1} value={value} disabled={disabled}
        aria-label={t(language, 'agent.question.answer')} placeholder={t(language, 'agent.composer.placeholder.interaction')}
        onChange={event => (onDraftChange ?? setLocalDraft)(event.target.value)}
        onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => {
          composing.current = false;
          if (commitFrame.current !== null) cancelAnimationFrame(commitFrame.current);
          commitFrame.current = requestAnimationFrame(() => { commitFrame.current = null; });
        }} onKeyDown={event => {
          const ime = composing.current || commitFrame.current !== null || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229;
          if (event.key === 'Enter' || (event.key === 'Escape' && ime)) event.stopPropagation();
          if (!ime && !event.defaultPrevented) submitReplyOnEnter(event);
        }} />
      <div className="local-agent__composer-footer"><div className="local-agent__composer-actions">
        <Button {...identity.action('skip', 'click')} size="compact" className="local-agent__interaction-secondary" disabled={disabled}
          onClick={() => answer(t(language, 'agent.interaction.skip'))}>{t(language, 'agent.interaction.skip')}</Button>
        <InputSend {...identity.action('submit', 'click')} disabled={disabled || !value.trim()}
          aria-label={t(language, 'agent.question.answer')} title={t(language, 'agent.composer.sendEnter')} />
      </div></div>
    </>}
  </form>;
}
