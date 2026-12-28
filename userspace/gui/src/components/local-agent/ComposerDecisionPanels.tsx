import { decodeShellCommandRules, isShellAuthorizationScope, sessionAuthorizationScope, type ShellAuthorizationScope } from '@achbit/protocol';
import { useSettingsStore } from '../../state/settingsStore';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { Activity, useLayoutEffect, useRef, useState } from 'react';
import { t, type UiLanguage } from '../../i18n';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { Button, IconButton, NativeSelect, PanelHeader } from '../../ui-components';
import type { AgentComposer } from './useAgentComposer';
import { MarkdownContent, MarkdownInline } from './BufferedMarkdown';
import { planOperationDetail } from './planReview';
import { ApprovalOperationDetails, approvalSummary, hasApprovalDetails, pluginSetupSummary } from './ApprovalOperationDetails';
import { ApprovalReviewReason } from './ApprovalReviewReason';
import GitHubPluginAccount from '../settings-center/sections/GitHubPluginAccount';
import { submitReplyOnEnter } from './replyKeyboard';
import { InputSend } from './InputSend';
import { InteractionOptions } from './InteractionOptions';
import { isAutomaticApproval, isAutomaticPlanReview } from './composerDecisions';
import type { LocalAgentState } from '../../state/localAgentStore';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useConversationSessionId } from './ConversationSessionScope';

type DecisionComposer = Pick<AgentComposer, 'pendingPlan' | 'pendingScopeAddition' | 'pendingInteraction'
  | 'pendingApproval' | 'submitting' | 'submitPlanDecision' | 'respondInteraction' | 'respondApproval' | 'projection'>
  & Partial<Pick<AgentComposer, 'cancelRun' | 'reassessRun'>>;

type QuestionComposer = Pick<AgentComposer, 'conversationKey' | 'interactionNavigation' | 'pendingPlan' | 'pendingScopeAddition'
  | 'pendingInteraction' | 'submitting' | 'submitPlanDecision' | 'respondInteraction' | 'projection'>;

type QuestionDrafts = Pick<AgentComposer, 'readInteractionDraft' | 'updateInteractionDraft'>;

export function ComposerQuestionPrompt({ language, composer, forwarded, drafts, planCancelAction }: {
  planCancelAction?: ReturnType<ReturnType<typeof useUiOwner>['action']>;
  language: UiLanguage; composer: QuestionComposer; drafts?: QuestionDrafts; forwarded?: { onDefer?: () => void };
}) {
  const { pendingPlan, pendingScopeAddition, pendingInteraction, interactionNavigation, submitting, submitPlanDecision, respondInteraction, projection } = composer;
  const identity = useUiOwner('composer.question', undefined, {
    conversationKey: composer.conversationKey, interactionId: pendingInteraction?.interactionId, planId: pendingPlan?.planId,
  });
  const confirmation = pendingInteraction?.kind === 'confirmation';
  const sendDecision = async (text: string) => {
    try { await respondInteraction(text, pendingInteraction?.interactionId); } catch { /* The shared store exposes the error. */ }
  };
  return <>
      {(pendingPlan || pendingInteraction) && (
        <section id={pendingPlan ? undefined : forwarded ? `${identity.instanceId}-interaction` : 'conversation-interaction'} tabIndex={-1}
          className={`local-agent__interaction-panel${pendingPlan ? ' local-agent__interaction-panel--plan' : drafts ? ' local-agent__question-card' : ''}`}>
            <PanelHeader className="local-agent__interaction-panel-heading">
              <span className="local-agent__interaction-caption">
                <AchbitShellIcon name={pendingPlan ? 'artifact' : 'question'} size={17} />
                {pendingPlan
                  ? t(language, pendingScopeAddition ? 'agent.plan.reviewScope' : 'agent.plan.review')
                  : t(language, confirmation ? 'agent.interaction.confirmation' : 'agent.interaction.question')}
              </span>
              <div className="local-agent__interaction-controls">
              {!pendingPlan && interactionNavigation && (!drafts || interactionNavigation.count > 1) && <div className="local-agent__interaction-navigation" role="group"
                aria-label={t(language, 'agent.interaction.navigation')}>
                <IconButton {...identity.action('previous', 'click')} icon="chevronLeft" size="compact" aria-label={t(language, 'agent.interaction.previous')}
                  title={t(language, 'agent.interaction.previous')} disabled={submitting || interactionNavigation.index === 0}
                  onClick={interactionNavigation.previous} />
                <span aria-live="polite">{interactionNavigation.index + 1}/{interactionNavigation.count}</span>
                <IconButton {...identity.action('next', 'click')} icon="chevronRight" size="compact" aria-label={t(language, 'agent.interaction.next')}
                  title={t(language, 'agent.interaction.next')} disabled={submitting || interactionNavigation.index === interactionNavigation.count - 1}
                  onClick={interactionNavigation.next} />
              </div>}
              {(forwarded ? forwarded.onDefer : pendingPlan || pendingInteraction?.allowFreeform) && <Button
                {...(planCancelAction ?? identity.action('close', 'click'))} type="button" variant="ghost" size="compact" disabled={submitting}
                aria-keyshortcuts={planCancelAction ? 'Escape' : undefined}
                title={t(language, forwarded ? 'agent.team.reviewLater' : pendingPlan ? 'agent.plan.ignoreAndStop' : 'agent.interaction.skip')}
                aria-label={t(language, forwarded ? 'agent.team.reviewLater' : pendingPlan ? 'agent.plan.closeReview' : 'agent.interaction.skip')}
                onClick={forwarded ? forwarded.onDefer : () => pendingPlan
                  ? void submitPlanDecision({ kind: 'cancel' })
                  : void sendDecision(t(language, 'agent.interaction.skip'))}>
                {pendingPlan && !forwarded ? <span>{t(language, 'agent.plan.ignoreAndStop')}</span>
                  : t(language, forwarded ? 'agent.team.reviewLater' : 'agent.interaction.skip')}
              </Button>}
              </div>
            </PanelHeader>
          <div
            key={JSON.stringify(['prompt', composer.conversationKey, pendingInteraction?.interactionId, pendingPlan?.planId, pendingPlan?.revision])}
            className="local-agent__interaction-document-scroll"
            tabIndex={0}
            role="region"
            aria-label={t(language, 'agent.interaction.details')}
          >
            <div className="local-agent__interaction-prompt">
              {pendingPlan
                ? pendingScopeAddition ? <>
                  <MarkdownContent decisionProse>{pendingScopeAddition.reason}</MarkdownContent>
                  <ul>{pendingScopeAddition.operations.map((operation, index) => <li key={index}>
                    <code>{(projection?.workspaceBindings.length ?? 0) > 1 ? `${projection?.workspaceBindings.find(binding => binding.workspaceId === operation.workspaceId)?.displayName ?? operation.workspaceId} · ` : ''}{planOperationDetail(operation, language)}</code>
                  </li>)}</ul>
                </> : <MarkdownInline>{pendingPlan.title}</MarkdownInline>
                : <MarkdownContent decisionProse>{pendingInteraction?.prompt ?? ''}</MarkdownContent>}
            </div>
          </div>
          {drafts && pendingInteraction && <QuestionAnswers key={JSON.stringify(['answers', composer.conversationKey, pendingInteraction.interactionId])}
            identity={identity} interaction={pendingInteraction} drafts={drafts} language={language}
            submitting={submitting} respond={respondInteraction} />}
        </section>
      )}
  </>;
}

export function QuestionAnswers({ identity, interaction, drafts, language, submitting, respond }: {
  identity: ReturnType<typeof useUiOwner>;
  interaction: NonNullable<QuestionComposer['pendingInteraction']>; drafts: QuestionDrafts;
  language: UiLanguage; submitting: boolean; respond: QuestionComposer['respondInteraction'];
}) {
  const { interactionId, allowFreeform, options } = interaction;
  const text = drafts.readInteractionDraft(interactionId);
  const [busy, setBusy] = useState(false);
  const submittingAnswer = useRef(false);
  const disabled = submitting || busy;
  const answer = async (response: string) => {
    if (disabled || submittingAnswer.current || !response.trim()) return;
    submittingAnswer.current = true;
    setBusy(true);
    try {
      await respond(response, interactionId);
    } catch { /* Keep the answer intact. The Session reports the error. */ }
    finally { submittingAnswer.current = false; setBusy(false); }
  };
  return <>
    <InteractionOptions interactionId={interactionId} surface="composer" options={options} disabled={disabled} onAnswer={answer} />
    {allowFreeform && <form className="local-agent__question-form" onSubmit={event => { event.preventDefault(); return answer(text); }}>
      <textarea {...identity.action('input', 'type')} rows={1} disabled={disabled}
        aria-label={t(language, 'agent.question.answer')} placeholder={t(language, 'agent.composer.placeholder.interaction')}
        value={text} onChange={event => drafts.updateInteractionDraft(interactionId, event.target.value)}
        onKeyDown={submitReplyOnEnter} />
      <InputSend {...identity.action('submit', 'click')} type="submit" disabled={disabled || !text.trim()}
        aria-label={t(language, 'agent.question.answer')} title={t(language, 'agent.composer.sendEnter')} />
    </form>}
  </>;
}

export function ComposerDecisionPanels({ language, composer, onSetPermissions, deferApprovalOnEscape = false }: {
  language: UiLanguage; composer: DecisionComposer; onSetPermissions?: LocalAgentState['setPermissions']; deferApprovalOnEscape?: boolean;
}) {
  const {
    pendingPlan,
    pendingScopeAddition,
    pendingInteraction,
    pendingApproval,
    submitting,
    submitPlanDecision,
    respondInteraction,
    respondApproval,
    projection,
  } = composer;
  const recovery = projection?.run?.approvalRecovery;
  const { cancelRun, reassessRun } = composer;
  const githubConnection = pendingApproval?.preview.reviewPolicy?.githubConnection === true;
  const resumeGitHubRead = githubConnection && pendingApproval?.preview.effects.length === 1 && pendingApproval.preview.effects[0] === 'network';
  const proposedScope = pendingApproval?.preview.authorizationScope;
  const offeredScopes = pendingApproval?.preview.authorizationScopes ?? [];
  const approvalScope = isShellAuthorizationScope(proposedScope) && offeredScopes.includes(proposedScope) ? proposedScope : undefined;
  const sessionScope = approvalScope && sessionAuthorizationScope(approvalScope);
  const hostApproval = proposedScope === 'runHostShell' || pendingApproval?.preview.operation?.executionScope === 'host';
  const primaryScope = hostApproval ? undefined : approvalScope;
  const allowHostRun = hostApproval && offeredScopes.includes('runHostShell');
  const allowSession = sessionScope && offeredScopes.includes(sessionScope);
  const approvalRef = useRef<HTMLElement>(null);
  const approvalAnswered = useRef(false);
  const sessionBrowser = pendingApproval?.preview.authorizationScope === 'sessionBrowser';
  const allowOnce = hostApproval || (pendingApproval && pluginSetupSummary(pendingApproval.preview, language));
  const allowLabel = t(language, sessionBrowser ? 'agent.approval.allowSession' : allowOnce ? 'agent.approval.allowOnce' : primaryScope ? 'agent.approval.allowRun' : 'agent.approval.allow');
  const runCommand = !recovery && pendingApproval?.preview.authorizationScopes?.includes('runCommand');
  const [detailsOpen, setDetailsOpen] = useState(false);
  const detailsButton = useRef<HTMLButtonElement>(null);
  const backButton = useRef<HTMLButtonElement>(null);
  const restoreDetailsFocus = useRef(false);
  const canInspect = Boolean(pendingApproval && (recovery || hasApprovalDetails(pendingApproval.preview) || runCommand));
  const showDetails = canInspect && detailsOpen;
  useLayoutEffect(() => {
    if (showDetails) {
      restoreDetailsFocus.current = true;
      backButton.current?.focus({ preventScroll: true });
    } else if (restoreDetailsFocus.current) {
      restoreDetailsFocus.current = false;
      detailsButton.current?.focus({ preventScroll: true });
    }
  }, [showDetails]);
  const setMainPermissions = useLocalAgentStore(state => state.setPermissions);
  const identity = useUiOwner('composer.decision', undefined, {
    sessionId: useConversationSessionId(), approvalId: pendingApproval?.approvalId,
    planId: pendingPlan?.planId, interactionId: pendingInteraction?.interactionId,
  });
  const setPermissions = onSetPermissions ?? setMainPermissions;
  const savedRules = useSettingsStore(state => state.effectiveSettings['agent.permissions.commandRules']);
  const patchSetting = useSettingsStore(state => state.patchUserSetting);
  const [ruleDecision, setRuleDecision] = useState<'allow' | 'ask' | 'deny'>('allow');
  const [savedDecision, setSavedDecision] = useState<'allow' | 'ask' | 'deny' | null>(null);
  const ruleSaved = savedDecision === ruleDecision;
  const [ruleSaving, setRuleSaving] = useState(false);
  const pendingRuleSave = useRef<symbol | null>(null);
  const [ruleError, setRuleError] = useState<string | null>(null);
  const reviewing = isAutomaticApproval(pendingApproval, projection?.run);
  const approvalTitle = recovery
    ? !cancelRun ? 'agent.approval.managed' : recovery === 'reassess' ? 'agent.approval.restart' : 'agent.approval.stopOnly'
    : githubConnection ? 'settings.gitHubPluginAccount.connectGitHub' : sessionBrowser ? 'agent.approval.browserQuestion' : 'agent.approval.question';
  const approvalTitleId = deferApprovalOnEscape ? `${identity.instanceId}-approval` : `approval-${pendingApproval?.approvalId}`;
  const reviewingPlan = isAutomaticPlanReview(pendingPlan, projection?.effectivePermissions);
  // Keep draft rules within one request, including when the next call is in the same turn.
  useLayoutEffect(() => {
    pendingRuleSave.current = null;
    approvalAnswered.current = false;
    restoreDetailsFocus.current = false;
    setDetailsOpen(false);
    setRuleDecision('allow');
    setSavedDecision(null); setRuleSaving(false); setRuleError(null);
    return () => { pendingRuleSave.current = null; };
  }, [projection?.sessionId, pendingApproval?.runId, pendingApproval?.callId, pendingApproval?.approvalId]);
  const saveRule = async () => {
    if (!pendingApproval?.preview.authorizationContext || pendingRuleSave.current) return;
    const sessionId = projection?.sessionId;
    const operation = Symbol('save-rule');
    pendingRuleSave.current = operation;
    let persisted = false;
    setRuleSaving(true); setRuleError(null);
    // Child decisions already supply a Session-bound callback. The main store's
    // callback selects at call time, so never invoke it after navigation away.
    const stillCurrent = () => pendingRuleSave.current === operation
      && (Boolean(onSetPermissions) || useLocalAgentStore.getState().sessionId === sessionId);
    try {
      const rules = decodeShellCommandRules(savedRules);
      const context = pendingApproval.preview.authorizationContext;
      const contextKey = JSON.stringify(context);
      const next = JSON.stringify([...rules.filter(rule => JSON.stringify(rule.context) !== contextKey), { decision: ruleDecision, context }]);
      const saved = await patchSetting('agent.permissions.commandRules', next);
      if (!saved) throw new Error(useSettingsStore.getState().errorMessage ?? t(language, 'settings.common.saveFailed'));
      if (!stillCurrent()) return;
      persisted = true;
      setSavedDecision(null);
      await setPermissions({ 'agent.permissions.commandRules': next });
      if (stillCurrent()) setSavedDecision(ruleDecision);
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      if (stillCurrent()) setRuleError(persisted ? t(language, 'agent.permission.ruleSaved') + ' · ' + detail : detail);
    } finally {
      if (pendingRuleSave.current === operation) {
        pendingRuleSave.current = null;
        setRuleSaving(false);
      }
    }
  };
  useLayoutEffect(() => {
    // A native Reader WebView can own focus while this document still reports body.
    // A forwarded request must not take over a keystroke meant for the parent conversation.
    if (pendingApproval && !reviewing && !showDetails && !deferApprovalOnEscape && document.hasFocus() && document.activeElement === document.body) approvalRef.current?.focus({ preventScroll: true });
  }, [pendingApproval?.approvalId, reviewing, deferApprovalOnEscape, showDetails]);
  const answerApproval = async (decision: 'allow' | 'deny', scope?: ShellAuthorizationScope) => {
    if (!pendingApproval || submitting || reviewing || recovery) return;
    // A late login must not override an explicit answer, even if sending it failed.
    approvalAnswered.current = true;
    try { await respondApproval(decision, scope); } catch { /* The store retains the original error. */ }
  };
  const sendDecision = async (text: string) => {
    if (!pendingInteraction || !text.trim() || submitting) return;
    try {
      await respondInteraction(text, pendingInteraction.interactionId);
    } catch {
      // The store reports the original command error; the shared draft is retained.
    }
  };
  return (
    <>
      {pendingPlan ? reviewingPlan ? <section className="local-agent__auto-review" aria-label={t(language, 'agent.plan.reviewing')}>
          <header><span className="local-agent__auto-review-spinner" aria-hidden="true" /><strong role="status">{t(language, 'agent.plan.reviewing')}</strong>
            <button {...identity.action('take-over-plan', 'click')} type="button" disabled={submitting} onClick={() => void setPermissions({ 'agent.permissions.workspaceMutation': 'plan' }).catch(() => {})}>{t(language, 'agent.permission.takeOver')}</button>
          </header>
        </section> : (
          <>
            {pendingPlan.review?.status === 'completed' && pendingPlan.review.decision && pendingPlan.review.reason
              && <ApprovalReviewReason language={language} review={{ decision: pendingPlan.review.decision, reason: pendingPlan.review.reason }} />}
            {Boolean(pendingPlan.workspaceRequests?.length) && <section className="local-agent__decision" aria-label={t(language, 'conversation.composerDecisionPanels.workspaceAccess')}>
              <header className="local-agent__decision-heading"><AchbitShellIcon name="shield" /><strong>{t(language, 'agent.plan.workspaceRequest')}</strong></header>
              <ul>{pendingPlan.workspaceRequests!.map(request => <li key={request.workspaceId}><code>{request.rootPath}</code></li>)}</ul>
            </section>}
            <ol className="local-agent__interaction-options">
              <li>
                <button {...identity.action('confirm-plan', 'click')} type="button" disabled={submitting}
                  title={pendingScopeAddition ? t(language, 'agent.plan.continuePhases') : undefined}
                  onClick={() => void submitPlanDecision({ kind: 'confirm' })}>
                  <span className="local-agent__interaction-option-marker" aria-hidden="true">1</span>
                  <span className="local-agent__interaction-option-copy"><b>{pendingPlan.workspaceRequests?.length ? t(language, 'agent.plan.confirmWorkspace') : t(language, pendingScopeAddition ? 'agent.plan.confirmScope' : 'agent.plan.confirm')}</b></span>
                </button>
              </li>
              {Boolean(pendingPlan.workspaceRequests?.length) && <li>
                <button {...identity.action('cancel-plan', 'click')} type="button" disabled={submitting} onClick={() => void submitPlanDecision({ kind: 'cancel' })}>
                  <span className="local-agent__interaction-option-marker" aria-hidden="true">2</span>
                  <span className="local-agent__interaction-option-copy"><b>{t(language, 'agent.plan.cancelWorkspace')}</b></span>
                </button>
              </li>}
            </ol>
          </>
      ) : pendingInteraction && <InteractionOptions interactionId={pendingInteraction.interactionId} surface="composer" options={pendingInteraction.options} disabled={submitting}
        onAnswer={response => { void sendDecision(response); }} />}
      {reviewing && pendingApproval && <section className="local-agent__auto-review" aria-label={t(language, 'agent.permission.reviewing')}>
        <header>
          <span className="local-agent__auto-review-spinner" aria-hidden="true" />
          <strong role="status">{t(language, 'agent.permission.reviewing')}</strong>
          <button {...identity.action('take-over-approval', 'click')} type="button" disabled={submitting} onClick={() => void setPermissions({ 'agent.permissions.shell': 'ask' }).catch(() => {})}>
            {t(language, 'agent.permission.takeOver')}
          </button>
        </header>
        <pre className="local-agent__auto-review-command"><code>{approvalSummary(pendingApproval.preview, language)}</code></pre>
        <ApprovalOperationDetails preview={pendingApproval.preview} language={language} />
      </section>}
      {pendingApproval && !reviewing && (
        <section
          ref={approvalRef}
          tabIndex={-1}
          className="local-agent__decision" data-approval-view={showDetails ? 'details' : 'summary'} data-browser={sessionBrowser || undefined}
          aria-labelledby={approvalTitleId}
          onKeyDown={(event) => {
            if (event.repeat || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229 || event.defaultPrevented || event.ctrlKey || event.altKey || event.metaKey) return;
            if (showDetails) {
              // Leave Enter to this view's HTML controls. Escape can only go back one level.
              if (event.key === 'Enter' || event.key === 'Escape') event.stopPropagation();
              if (event.key === 'Escape') {
                event.preventDefault();
                setDetailsOpen(false);
              }
              return;
            }
            if (recovery) return;
            // The forwarding surface owns deferral; Escape is never a child approval response there.
            if ((event.key === 'Escape' && !deferApprovalOnEscape) || (event.key === 'Enter' && event.target === approvalRef.current)) {
              event.preventDefault();
              event.stopPropagation();
              void answerApproval(event.key === 'Escape' ? 'deny' : 'allow', event.key === 'Enter' ? primaryScope : undefined);
            }
          }}
        >
          {canInspect && <div className="local-agent__approval-page" hidden={!showDetails}>
            <div className="local-agent__approval-subheader">
              <Button size="compact" {...identity.action('back', 'click')} className="local-agent__approval-back" ref={backButton} type="button"
                aria-keyshortcuts="Escape" onClick={() => setDetailsOpen(false)}>
                <AchbitShellIcon name="chevronLeft" size={15} />{t(language, 'agent.approval.back')}
              </Button>
              <strong id={showDetails ? approvalTitleId : undefined}>{t(language, 'agent.approval.detailsTitle')}</strong>
            </div>
            <div className="local-agent__approval-body">
              {showDetails && (recovery && projection?.pendingApprovals ? projection.pendingApprovals : [pendingApproval])
                .map(item => item.runId === pendingApproval.runId && <ApprovalOperationDetails key={item.approvalId}
                  preview={item.preview} language={language} inline readOnly={Boolean(recovery)} />)}
              {runCommand && <section className="local-agent__approval-rule local-agent__decision-scope">
                <h4>{t(language, 'agent.approval.commandRules')}</h4>
                {pendingApproval.preview.authorizationContext && <div className="local-agent__permission-save-rule">
                  <NativeSelect {...identity.action('rule-decision', 'select')} aria-label={t(language, 'settings.commandRules.title')} disabled={ruleSaving} value={ruleDecision}
                    onChange={event => { setRuleError(null); setRuleDecision(event.target.value as 'allow' | 'ask' | 'deny'); }}>
                    {(['allow', 'ask', 'deny'] as const).map(mode => <option key={mode} value={mode}>{t(language, `agent.permission.${mode}`)}</option>)}
                  </NativeSelect>
                  <Button size="compact" variant="secondary" {...identity.action('save-rule', 'click')} type="button"
                    disabled={submitting || reviewing || ruleSaving || ruleSaved} onClick={() => void saveRule()}>
                    {t(language, ruleSaved ? 'agent.permission.ruleSaved' : 'agent.permission.saveRule')}
                  </Button>
                  {ruleError && <p role="alert">{ruleError}</p>}
                </div>}
                <p>{t(language, 'agent.permission.grantHelp')}</p>
              </section>}
            </div>
          </div>}
          {!showDetails && <>
            <header className="local-agent__decision-heading">
              <span className="local-agent__decision-mark" aria-hidden="true">
                <AchbitShellIcon name={sessionBrowser ? 'browser' : 'shield'} />
              </span>
              <span>{t(language, sessionBrowser ? 'agent.approval.browser' : 'agent.approval.toolPermission')}</span>
            </header>
            <strong className="local-agent__decision-title" id={approvalTitleId}>
              {t(language, approvalTitle)}
            </strong>
            {canInspect && <Button size="compact" {...identity.action('scope', 'click')} type="button" ref={detailsButton}
              className="local-agent__approval-details" onClick={() => setDetailsOpen(true)}>
              {t(language, 'agent.approval.details')}<AchbitShellIcon name="chevronRight" size={14} />
            </Button>}
            <pre className="local-agent__decision-command">
              <code>{githubConnection ? [pendingApproval.preview.operation?.toolName, ...pendingApproval.preview.logicalTargets].join(' · ') : approvalSummary(pendingApproval.preview, language)}</code>
            </pre>
          </>}
          {/* Keep the initiating login with this approval, but pause polling and auto-resume in details. */}
          {!recovery && githubConnection && <Activity key={JSON.stringify([projection?.sessionId, pendingApproval.approvalId])} mode={showDetails ? 'hidden' : 'visible'}>
            <GitHubPluginAccount inline chinese={language === 'zh-CN'} deferResume={resumeGitHubRead && submitting}
              onConnected={resumeGitHubRead ? () => { if (!approvalAnswered.current) void answerApproval('allow'); } : undefined} />
          </Activity>}
          {!showDetails && <>
            {pendingApproval.preview.review && <ApprovalReviewReason review={pendingApproval.preview.review} language={language} />}
            {recovery ? cancelRun && <div className="local-agent__decision-actions">
              <div className="local-agent__approval-primary">
                <Button {...identity.action('stop-run', 'click')} size="compact" disabled={submitting}
                  onClick={() => void cancelRun().catch(() => { /* Store displays failures. */ })}>
                  {t(language, 'agent.approval.stopRun')}
                </Button>
                {recovery === 'reassess' && reassessRun && <Button {...identity.action('reassess', 'click')} size="compact" variant="primary"
                  className="local-agent__decision-allow" disabled={submitting}
                  onClick={() => void reassessRun().catch(() => { /* Store displays failures. */ })}>
                  {t(language, 'agent.approval.reassess')}
                </Button>}
              </div>
            </div> : <div className="local-agent__decision-actions">
              {(allowHostRun || allowSession) &&
                <div className="local-agent__approval-extended" role="group"
                  aria-label={t(language, 'agent.approval.extended')}>
                  {allowHostRun && <button {...identity.action('allow-host-run', 'click')} type="button"
                    className="local-agent__decision-session" disabled={submitting || reviewing}
                    aria-label={t(language, 'agent.permission.scope.runHostShell')}
                    title={t(language, 'agent.permission.scope.runHostShell')}
                    onClick={() => void answerApproval('allow', 'runHostShell')}
                  >{t(language, 'agent.approval.forTask')}</button>}
                  {allowSession && <button
                    {...identity.action('allow-session', 'click')}
                    type="button"
                    className="local-agent__decision-session"
                    aria-label={t(language, `agent.permission.scope.${sessionScope}`)}
                    title={t(language, `agent.permission.scope.${sessionScope}`)}
                    disabled={submitting || reviewing}
                    onClick={() => void answerApproval('allow', sessionScope)}
                  >{t(language, 'agent.approval.forSession')}</button>}
                </div>}
              <div className="local-agent__approval-primary">
                <button
                  {...identity.action('deny', 'click')}
                  type="button"
                  aria-label={t(language, 'agent.approval.deny')}
                  aria-keyshortcuts={deferApprovalOnEscape ? undefined : 'Escape'}
                  disabled={submitting || reviewing}
                  onClick={() => void answerApproval('deny')}
                ><span>{t(language, 'agent.approval.deny')}</span>{!deferApprovalOnEscape && <kbd aria-hidden="true">Esc</kbd>}</button>
                <button
                  {...identity.action('allow', 'click')}
                  type="button"
                  className="local-agent__decision-allow"
                  aria-label={allowLabel}
                  title={primaryScope ? t(language, `agent.permission.scope.${primaryScope}`) : undefined}
                  aria-keyshortcuts="Enter"
                  disabled={submitting || reviewing}
                  onClick={() => void answerApproval('allow', primaryScope)}
                ><span>{allowLabel}</span><kbd aria-hidden="true">↵</kbd></button>
              </div>
            </div>}
          </>}
        </section>
      )}
    </>
  );
}
