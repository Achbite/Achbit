import { useFilePathHint } from './useFilePathHint';
import { sandboxProgramReport } from '@achbit/protocol';
import { deferredShell } from '../../services/desktopHistory';
import { useHistoryDetail } from './useHistoryDetail';
import { ShellLiveOutput, ToolElapsed, useShellStop } from './ShellCommandProgress';
import { ShellHistoryPanel } from './ShellHistoryPanel';
import { UiRegion } from '../../ui-plugins/UiRegion';
import { batchConflictRole, hostedEntryKey, type BatchConflictSummary, type HostedBlock, type HostedDraftGroup } from './conversationItems';
import { historyShellCommand, isPendingShell, isRunningShell, shellCommandPreview, shellStatusKey, type BlockingShell } from './shellProgress';
import './shellProgress.css';
import React, { useMemo, useRef } from 'react';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import type { ActivityProjection, ArtifactProjection, ProviderHostedActivityProjection, SessionProjection } from '@achbit/protocol';
import { localizedError, t, type UiLanguage } from '../../i18n';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { UiPluginSlotView, useDisplayTheme } from '../../ui-plugins/UiPlugins';
import { isAutomaticApproval } from './composerDecisions';
import { ApprovalActivity } from './ApprovalActivity';
import { AgentActivityDisclosure } from './agentNavigation';
import { FileChanges } from './FileChanges';
import { FileReadPreview } from './FileReadPreview';
import { changedFiles } from './fileChangeSummary';
import { useConversationSessionId } from './ConversationSessionScope';
import { changedFileTarget, requestReader } from './readerState';
import { resourceFilename } from './resourceLinks';
import { useConversationRowState } from './ConversationVirtualRow';
import { ComputerActivity, computerActivitySummary } from './ComputerActivity';

// Keep quoted, otherwise invisible NULs legible without changing the rejection record.
const rejectionText = (text: string) => text.replaceAll('\0', '\\u0000');

function shellWriteScopeLabel(language: UiLanguage, writeScope: string): string {
  const key = `agent.tool.shell.writeScope.${writeScope}`;
  const label = t(language, key);
  return label === key ? writeScope : label;
}

interface ToolActivityGroupProps {
  run?: SessionProjection['run'];
  artifacts?: readonly ArtifactProjection[];
  foregroundShells?: readonly BlockingShell[];
  pendingApprovals?: SessionProjection['pendingApprovals'];
  pendingApproval?: SessionProjection['pendingApproval'];
  reviewingApproval?: boolean;
  activities: ActivityProjection[];
  batchConflicts?: BatchConflictSummary[];
  hostedDraft?: HostedDraftGroup;
  hostedKeys?: ReadonlyMap<string, string>;
  language: UiLanguage;
  onExpand(node?: HTMLElement): void;
  onOpenWorkspaceResource(workspaceId: string, logicalPath: string): void;
}

export const ToolActivityGroup: React.FC<ToolActivityGroupProps> = ({
  artifacts = [], foregroundShells = [], run,
  activities, batchConflicts, hostedDraft, hostedKeys, pendingApprovals, pendingApproval, reviewingApproval = false,
  language,
  onExpand,
  onOpenWorkspaceResource,
}) => {
  const tools = activities.filter(activity => !activity.agent);
  const blocks = hostedDraft?.blocks ?? [];
  const liveRunId = run && !run.approvalRecovery && ['running', 'waiting'].includes(run.status) ? run.runId : undefined;
  const live = tools.filter(a => liveRunId && a.runId === liveRunId && a.kind !== 'approval' && !a.notExecuted);
  const foreground = (a: ActivityProjection) => foregroundShells.some(f => f.activityId === a.activityId && f.runId === a.runId);
  const running = live.filter(a => a.status === 'active' && !foreground(a));
  const active = running.length;
  const pending = live.filter(a => a.status === 'requested' || a.status === 'waiting');
  const decisions = run?.approvalRecovery ? [] : pendingApprovals ?? (pendingApproval ? [pendingApproval] : []);
  const approvalFor = (activity: ActivityProjection) => decisions.find(item =>
    item.runId === activity.runId && item.callId === activity.callId);
  const reviewing = (activity: ActivityProjection) => pendingApprovals
    ? isAutomaticApproval(approvalFor(activity) ?? null, run) : reviewingApproval;
  const approvals = pending.filter(approvalFor).length;
  const queued = pending.length - approvals;
  // The decision panel owns live review and authorization. Never open history on status changes.
  const [expanded, setExpanded] = useConversationRowState('tool-group:expanded', false);
  const first = activities[0];
  const firstDraft = hostedDraft?.blocks[0];
  const groupId = first ? (hostedKeys?.get(first.activityId) ?? first.activityId)
    : hostedDraft && firstDraft && hostedEntryKey(hostedDraft.runId, hostedDraft.turnId, firstDraft.providerCallId);
  const identity = useUiOwner('conversation.tool-group', undefined, {
    sessionId: useConversationSessionId(), groupId,
  });
  const summaryRef = useRef<HTMLButtonElement>(null);
  const changeExpanded = (next: React.SetStateAction<boolean>) => {
    if (typeof next === 'boolean' && next === expanded) return;
    onExpand(summaryRef.current ?? undefined);
    setExpanded(typeof next === 'function' ? next(expanded) : next);
  };
  const runningShell = !expanded && running.some(isRunningShell);
  const hasTools = tools.length > 0 || blocks.length > 0;
  const conflictLabels = (batchConflicts ?? []).map(({ sources, peers }) =>
    t(language, 'agent.tool.batchConflict.summary', { sources, peers }));
  // A pure rejected batch never ran its advertised actions. Merged rows can also
  // contain real work from other requests; preserve its own status in the heading.
  const actions = conflictLabels.length ? tools.filter(activity => !batchConflictRole(activity)) : tools;
  const summary = [...(actions.length || blocks.length ? [toolGroupSummary(actions, language, blocks)] : []), ...conflictLabels].join(' · ');
  const regionData = (values: ActivityProjection[]) => !activities.length && hostedDraft
    ? { kind: 'providerHosted' as const, blocks, expanded }
    : { kind: 'activities' as const, activities: values, ...(blocks.length ? { blocks } : {}), expanded };
  const hostedEntry = (key: string, hosted: ProviderHostedActivityProjection, status: ActivityProjection['status']) =>
    <ProviderHostedEntry key={key} entryKey={key} hosted={hosted} status={status} language={language} onExpand={onExpand} />;
  if (!hasTools && first?.agent) return <UiRegion slot="activity.row" data={regionData(activities)} actions={{ setExpanded: changeExpanded }}>
    <article {...identity.part('root')} className="local-agent__tool-group"><AgentActivityDisclosure activities={activities} language={language} expanded={expanded}
      summaryAction={identity.action('toggle','click')} onChange={(next, node) => { onExpand(node); setExpanded(next); }} /></article>
  </UiRegion>;
  return (
    <UiRegion slot="activity.row" data={regionData(activities)} actions={{ setExpanded: changeExpanded }}><article {...identity.part('root')} data-live={Boolean(active) || undefined} className={`local-agent__tool-group${expanded ? ' local-agent__tool-group--expanded' : ''}`}>
      <div className="local-agent__tool-group-heading">{hasTools && <UiRegion slot="activity.summary" data={regionData(tools)} actions={{ setExpanded: changeExpanded }}><button
        {...identity.action('toggle', 'click')} ref={summaryRef}
        type="button"
        className="local-agent__tool-group-summary"
        aria-expanded={expanded}
        title={summary}
        data-conversation-disclosure={`tool-group:${groupId}`}
        onClick={() => changeExpanded(current => !current)}
      >
        <span className="local-agent__tool-group-icon">
          <AchbitShellIcon
            name={tools.every((activity) => activity.kind === 'providerHosted')
              ? 'search'
              : 'tool'}
          />
        </span>
        <strong>{summary}</strong>
        <span className="local-agent__tool-group-tail">
          {active > 0 && <span>{t(language, 'agent.activity.activeTools', { count: active })}</span>}
          {approvals > 0 && <span className="local-agent__tool-approval-count">{t(language, 'agent.activity.approvals', { count: approvals })}</span>}
          {queued > 0 && <span>{t(language, 'agent.activity.queuedTools', { count: queued })}</span>}
          {runningShell ? <span className="local-agent__shell-running" role="img" aria-label={t(language, 'agent.tool.shell.running')} title={t(language, 'agent.tool.shell.running')}>
            <span className="local-agent__run-spinner" aria-hidden="true" />
          </span> : !expanded && active > 0 && <span className="local-agent__run-spinner" aria-hidden="true" />}
          <span className="local-agent__tool-group-chevron" aria-hidden="true"><AchbitShellIcon name="chevronRight" /></span>
        </span>
      </button></UiRegion>}</div>
      {expanded && hasTools && (
        <UiRegion slot="activity.detail" data={regionData(tools)} actions={{ setExpanded: changeExpanded }}><div className="local-agent__tool-group-items" data-help-group="">
          {[...tools.map((activity) => (
            activity.providerHosted ? hostedEntry(hostedKeys?.get(activity.activityId) ?? activity.activityId, activity.providerHosted, activity.status)
              : activity.kind === 'approval' ? <ApprovalActivity key={activity.activityId} activity={activity} language={language}
              pending={!!approvalFor(activity)} reviewing={reviewing(activity)} onExpand={onExpand} />
              : <ToolActivityEntry
              activity={activity}
              live={Boolean(liveRunId && activity.runId === liveRunId)}
              foreground={foreground(activity)}
              waitingForApproval={!!approvalFor(activity) && !reviewing(activity)}
              artifacts={artifacts}
              key={activity.activityId}
              language={language}
              onExpand={onExpand}
              onOpenWorkspaceResource={onOpenWorkspaceResource}
            />
          )), ...(hostedDraft?.blocks.map(block => hostedEntry(hostedEntryKey(hostedDraft.runId, hostedDraft.turnId, block.providerCallId), block, block.status)) ?? [])]}
        </div></UiRegion>
      )}
    </article></UiRegion>
  );
};

interface ProviderHostedEntryProps {
  entryKey: string;
  hosted: ProviderHostedActivityProjection;
  status: ActivityProjection['status'];
  language: UiLanguage;
  onExpand(node?: HTMLElement): void;
}

const ProviderHostedEntry: React.FC<ProviderHostedEntryProps> = ({ entryKey, hosted, status, language, onExpand }) => {
  const [expanded, setExpanded] = useConversationRowState(`hosted:${entryKey}:expanded`, false);
  const identity = useUiOwner('conversation.hosted-tool', undefined, {
    sessionId: useConversationSessionId(), providerCallId: hosted.providerCallId,
  });
  const actionType = providerHostedActionType(hosted.action);
  const fieldLabels: Record<string, string> = {
    queries: 'agent.providerHosted.detail.queries',
    query: 'agent.providerHosted.detail.queries',
    url: 'agent.providerHosted.detail.url',
    pattern: 'agent.providerHosted.detail.pattern',
    sources: 'agent.providerHosted.detail.sources',
  };
  return (
    <div className={`local-agent__tool-entry local-agent__tool-entry--${status}`}>
      <button {...identity.action('toggle', 'click')} type="button" className="local-agent__tool-entry-heading" data-conversation-disclosure={`hosted:${entryKey}`} aria-expanded={expanded} onClick={(event) => {
        onExpand(event.currentTarget);
        setExpanded((value) => !value);
      }}>
        <span className="local-agent__tool-entry-icon"><AchbitShellIcon name="search" /></span>
        <strong>{providerHostedSummary(hosted, status, language)}</strong>
        {status !== 'completed' && <span>{toolActivityStatus(status, language)}</span>}
        <span className="local-agent__tool-entry-chevron" aria-hidden="true"><AchbitShellIcon name="chevronRight" /></span>
      </button>
      {expanded && <div className="local-agent__tool-entry-details">
        <dl>
          <div>
            <dt>{t(language, 'agent.providerHosted.detail.status')}</dt>
            <dd>{toolActivityStatus(status, language)}</dd>
          </div>
          {actionType && (
            <div>
              <dt>{t(language, 'agent.providerHosted.detail.action')}</dt>
              <dd><code>{actionType}</code></dd>
            </div>
          )}
          {hosted.action !== undefined && Object.entries(hosted.action).filter(([field]) => field !== 'type').map(([field, value]) => (
            <div key={field}>
              <dt>{fieldLabels[field] ? t(language, fieldLabels[field]) : field}</dt>
              <dd><code>{typeof value === 'string'
                ? value
                : Array.isArray(value) && value.every((item) => typeof item === 'string')
                  ? value.join('\n')
                  : JSON.stringify(value, null, 2)}</code></dd>
            </div>
          ))}
          <div>
            <dt>{t(language, 'agent.providerHosted.detail.providerTool')}</dt>
            <dd><code>{hosted.providerToolType}</code></dd>
          </div>
          <div>
            <dt>{t(language, 'agent.providerHosted.detail.providerCallId')}</dt>
            <dd><code>{hosted.providerCallId}</code></dd>
          </div>
        </dl>
      </div>}
    </div>
  );
};

interface ToolActivityEntryProps {
  activity: ActivityProjection;
  live: boolean;
  foreground: boolean;
  waitingForApproval: boolean;
  artifacts: readonly ArtifactProjection[];
  language: UiLanguage;
  onExpand(node?: HTMLElement): void;
  onOpenWorkspaceResource(workspaceId: string, logicalPath: string): void;
}

const ToolActivityEntry: React.FC<ToolActivityEntryProps> = ({
  activity, waitingForApproval, live, foreground,
  artifacts,
  language,
  onExpand,
  onOpenWorkspaceResource,
}) => {
  const [expanded, setExpanded] = useConversationRowState(`tool:${activity.activityId}:expanded`, false);
  const theme = useDisplayTheme();
  const sessionId = useConversationSessionId();
  const identity = useUiOwner('conversation.tool', undefined, { sessionId, activityId: activity.activityId });
  const activities = useMemo(() => [activity], [activity]);
  const files = useMemo(() => changedFiles(activities), [activities]);
  const tool = activity.tool;
  const shell = tool?.shell;
  const process = tool?.process;
  const sandbox = shell?.sandbox ?? process?.sandbox;
  const host = shell?.host ?? process?.host;
  const deferred = deferredShell(activity);
  const detail = useHistoryDetail(expanded ? deferred?.output : undefined);
  const shellSummary = shell?.result ?? deferred?.summary;
  const { canStop, stopping, stop, error: stopError } = useShellStop(sessionId, activity);
  const command = historyShellCommand(activity);
  const commandResult = shellSummary ?? process?.result;
  const unfinished = (commandResult && (commandResult.timedOut || commandResult.exitCode !== 0))
    || (host && (host.commandOutcome !== 'exited' || host.exitCode !== 0 || host.tempCleanup === 'failed'));
  const needsApproval = waitingForApproval && ['requested', 'waiting'].includes(activity.status);
  const shellState = needsApproval ? 'agent.activity.waiting.approval'
    : stopping && canStop ? 'agent.tool.shell.stopping'
      : shellStatusKey(activity.status === 'completed' && unfinished ? 'failed' : activity.status);
  const programReport = sandboxProgramReport(sandbox, { toolName: tool?.operation, status: activity.status, errorCode: tool?.error?.code },
    commandResult?.exitCode);
  // Historical foreground cleanup failures can have a bounded receipt but no ordinary shell result.
  const receiptOnly = !shellSummary && !process ? shell?.host : undefined;
  const savedOutput = shell?.result ?? detail.value ?? receiptOnly;
  const liveOutput = activity.liveOutput ?? process?.output;
  const resources = tool?.resources.filter((resource) => !(command && resource.label === '.' && (!resource.logicalPath || resource.logicalPath === '.')) && !(resource.kind === 'workspacePath'
    && tool.fileChanges?.some((change) => change.workspaceId === resource.workspaceId && change.path === resource.logicalPath))) ?? [];
  const file = activity.status === 'completed' && isFileMutationOperation(tool?.operation) && files.length === 1 ? files[0] : undefined;
  const readFile = activity.status === 'completed' && tool?.operation === 'fs.read'
    ? resources.find(resource => resource.kind === 'workspacePath' && resource.workspaceId && resource.logicalPath) : undefined;
  const filePath = file?.path ?? readFile?.logicalPath;
  const hintPath = readFile && /^(?:[a-z]:[\\/]|[\\/])/iu.test(readFile.label)
    && !readFile.workspaceId?.startsWith('input-workspace-') ? readFile.label : filePath;
  const fileHint = useFilePathHint(sessionId, file ? files : undefined);
  const link = hintPath && sessionId ? fileHint(readFile?.workspaceId ?? file!.changes.at(-1)!.change.workspaceId, hintPath) : undefined;
  const toggleExpanded = (event: React.MouseEvent<HTMLButtonElement>) => {
    onExpand(event.currentTarget);
    setExpanded(!expanded);
  };
  if (tool?.computer) return <ComputerActivity activity={activity} computer={tool.computer} artifacts={artifacts}
    language={language} statusLabel={toolActivityStatus(activity.status, language)} onExpand={onExpand} />;
  const metadata = expanded && !filePath && <dl>
    <div>
      <dt>{t(language, 'agent.tool.detail.operation')}</dt>
      <dd><code>{tool?.operation ?? activity.label}</code></dd>
    </div>
    {sandbox && <div><dt>{t(language, 'agent.tool.shell.sandbox')}</dt><dd>
      {t(language, sandbox.actualBackend ? 'agent.tool.shell.backendUsed' : 'agent.tool.shell.backendSelected', { backend: sandbox.actualBackend ?? sandbox.selectedBackend })}
      {' · '}{t(language, `agent.tool.shell.phase.${sandbox.phase}`)} (<code>{sandbox.operation}</code>)
      {' · '}{t(language, `agent.tool.shell.started.${sandbox.commandStarted}`)}
      {' · '}{t(language, sandbox.networkGranted ? 'agent.tool.shell.networkGranted' : 'agent.tool.shell.networkOffline')}
      {sandbox.processReaped === true && <> · {t(language, 'agent.tool.shell.processReaped')}</>}
      {sandbox.outputArchived === true && <> · {t(language, 'agent.tool.shell.outputArchived')}</>}
      {sandbox.tempCleanup && <> · {t(language, `agent.tool.shell.scratch.${sandbox.tempCleanup}`)}</>}
      {programReport && <> · {t(language, `agent.tool.shell.${programReport}`)}</>}
      {sandbox.nativeError && <> · <code>{sandbox.nativeError.domain}: {sandbox.nativeError.code}</code></>}
    </dd></div>}
    {!command && process && <div><dt>{t(language, 'agent.tool.shell.command')}</dt><dd><code>{process.command}</code></dd></div>}
    {shell && (
      <>
        {shell.cwd && shell.cwd !== '.' && <div>
          <dt>{t(language, 'agent.tool.shell.cwd')}</dt>
          <dd><code>{shell.cwd}</code></dd>
        </div>}
        {shellSummary && (
          <>
            <div>
              <dt>{t(language, 'agent.tool.shell.environment')}</dt>
              <dd>{t(language, 'agent.tool.shell.environmentValue', {
                shell: shellSummary.environment.shell,
              })}</dd>
            </div>
            <div>
              <dt>{t(language, 'agent.tool.shell.writeScope')}</dt>
              <dd>{shellWriteScopeLabel(language, shellSummary.environment.writeScope)}</dd>
            </div>
          </>
        )}
      </>
    )}
  </dl>;
  const visibleOutput = savedOutput ?? liveOutput;
  const stopped = activity.status === 'cancelled' || host?.commandOutcome === 'cancelled';
  const timedOut = commandResult?.timedOut || host?.commandOutcome === 'timedOut';
  const exit = commandResult?.exitCode ?? host?.exitCode;
  const nonZero = exit != null && exit !== 0;
  const success = activity.status === 'completed' && !unfinished && !tool?.error && !activity.notExecuted && !activity.interruption && !activity.inputRejection;
  const problem = Boolean(tool?.error || tool?.projectionError || activity.inputRejection || activity.interruption
    || activity.status === 'failed' || (unfinished && !stopped) || host?.tempCleanup === 'failed');
  const outcome = activity.notExecuted ? notExecutedStatus(activity, language)
    : t(language, stopped ? 'agent.tool.shell.stopped' : timedOut ? 'agent.tool.shell.timedOut'
      : success ? 'agent.tool.shell.success'
      : activity.status === 'rejected' || activity.status === 'denied' ? 'agent.tool.status.' + activity.status
      : nonZero || activity.status === 'failed' ? 'agent.tool.status.failed' : shellState ?? 'agent.tool.shell.incomplete');
  const failure = tool?.error ?? tool?.projectionError ?? activity.inputRejection ?? activity.interruption;
  const errorSummary = !problem ? undefined
    : failure?.message.includes('guardian exited before Shell launch was confirmed') ? t(language, 'agent.tool.shell.unconfirmed')
    : host?.tempCleanup === 'failed' ? t(language, 'agent.tool.shell.scratch.failed')
    : nonZero && !stopped && !timedOut ? t(language, 'agent.tool.shell.exit', { code: exit })
    : failure && failure.message !== visibleOutput?.stderr?.trim() ? localizedError(language, failure.message, failure.code) : undefined;
  const information = expanded && <>
          {tool?.error && <p className="local-agent__tool-error" role="status"><code>{tool.error.code}</code>: <span title={tool.error.message}>{localizedError(language, tool.error.message, tool.error.code)}</span></p>}
          {tool?.projectionError && <p className="local-agent__tool-error" role="status"><code>{tool.projectionError.code}</code>: <span title={tool.projectionError.message}>{command ? tool.projectionError.message : localizedError(language, tool.projectionError.message, tool.projectionError.code)}</span></p>}
          {Boolean(tool?.shellIntents?.length) && <div className="local-agent__tool-resources">
            {tool!.shellIntents!.map((intent, index) => <div key={index}>
              <small>{t(language, intent.kind === 'search' ? 'agent.tool.shell.searchTarget' : 'agent.tool.shell.readTarget')}</small>{' '}
              <code>{intent.targets.join(', ') || t(language, 'agent.tool.shell.pipelineInput')}</code>
              {intent.query !== undefined && <span>{' · '}{intent.query}</span>}
            </div>)}
          </div>}
          {host && <div className="local-agent__shell-result-meta">
            {!commandResult && <span>{t(language, 'agent.tool.shell.exit', { code: host.exitCode ?? t(language, 'agent.tool.shell.noExitCode') })}</span>}
            {receiptOnly?.durationMs !== undefined && <span>{t(language, 'agent.tool.shell.duration', { duration: receiptOnly.durationMs })}</span>}
            {host.commandOutcome === 'timedOut' && <span>{t(language, 'agent.tool.shell.timedOut')}</span>}
            {host.commandOutcome === 'cancelled' && <span>{t(language, 'agent.tool.shell.stopped')}</span>}
            {host.tempCleanup === 'failed' && <span>{t(language, 'agent.tool.shell.scratch.failed')}</span>}
            {receiptOnly?.truncated && <span>{t(language, 'agent.tool.shell.truncated')}</span>}
          </div>}
          <FileChanges activities={activities} inlineDiff />
          {readFile && sessionId && <FileReadPreview sessionId={sessionId} workspaceId={readFile.workspaceId!} path={readFile.logicalPath!} hintPath={hintPath} language={language} />}
          {!filePath && metadata}
          {activity.interruption && <p role="status">{activity.interruption.message}</p>}
          {activity.notExecuted && <p role="status">{notExecutedStatus(activity, language)}</p>}
          {activity.inputRejection && (
            <div className="local-agent__input-rejection">
              <p><code>{activity.inputRejection.code}</code>: <span title={rejectionText(activity.inputRejection.message)}>{rejectionText(localizedError(language, activity.inputRejection.message, activity.inputRejection.code))}</span></p>
              {activity.inputRejection.issues.map((issue, index) => (
                <div key={`${issue.path}:${issue.rule}:${index}`}>
                  <code>{rejectionText(issue.path)} · {issue.rule}</code>
                  {issue.message !== activity.inputRejection!.message && <span>{rejectionText(issue.message)}</span>}
                  {issue.expected !== undefined && <code>{JSON.stringify(issue.expected)}</code>}
                </div>
              ))}
            </div>
          )}
          {resources.some(resource => resource !== readFile) && (
            <div className="local-agent__tool-resources">
              {resources.filter(resource => resource !== readFile).map((resource, index) => {
                const key = `${resource.kind}:${resource.workspaceId ?? ''}:${resource.logicalPath ?? resource.uri ?? resource.label}:${index}`;
                if (
                  resource.kind === 'workspacePath'
                  && resource.workspaceId
                  && resource.logicalPath
                ) {
                  return (
                    <UiRegion slot="activity.summary"><button
                      type="button"
                      key={key}
                      onClick={() => onOpenWorkspaceResource(
                        resource.workspaceId!, resource.logicalPath!,
                      )}
                    >
                      {resource.label}
                    </button></UiRegion>
                  );
                }
                if (resource.kind === 'url' && resource.uri) {
                  return (
                    <a href={resource.uri} key={key} rel="noreferrer" target="_blank">
                      {resource.label}
                    </a>
                  );
                }
                return <span key={key}>{resource.label}</span>;
              })}
            </div>
          )}
  </>;
  return (
    <div className={`local-agent__tool-entry local-agent__tool-entry--${activity.status}${command ? ' local-agent__tool-entry--shell' : ''}`}>
      <UiRegion slot="activity.summary">{link && filePath && sessionId ? <div className="local-agent__tool-file-heading">
        <button {...identity.action('open-file', 'click')} type="button" className="local-agent__tool-entry-heading local-agent__tool-file-link" {...link.button} onClick={() => {
          if (readFile) {
            requestReader(sessionId, { kind: 'workspace', workspaceId: readFile.workspaceId!, logicalPath: filePath });
            return;
          }
          requestReader(sessionId, changedFileTarget(file!));
        }}>
          <span className="local-agent__tool-entry-icon"><AchbitShellIcon name={readFile ? 'artifact' : 'compose'} /></span>
          <strong>{t(language, readFile ? 'agent.tool.activity.readPath' : tool?.operation === 'fs.delete' ? 'agent.tool.activity.deletedPath' : 'agent.tool.activity.editedPath', { path: '' })}<span {...link.name}>{resourceFilename(filePath)}</span></strong>
        </button>
        {link.hint}
        <button {...identity.action('toggle', 'click')} type="button" className="local-agent__tool-entry-heading" data-conversation-disclosure={`tool:${activity.activityId}`} aria-label={toolActivitySummary(activity, language)} aria-expanded={expanded} onClick={toggleExpanded}>
          <span className="local-agent__tool-entry-chevron" aria-hidden="true"><AchbitShellIcon name="chevronRight" /></span>
        </button>
      </div> : <div className="local-agent__tool-entry-actions"><button
        {...identity.action('toggle', 'click')}
        type="button"
        className="local-agent__tool-entry-heading"
        aria-expanded={expanded}
        data-conversation-disclosure={`tool:${activity.activityId}`}
        onClick={toggleExpanded}
      >
        <span className="local-agent__tool-entry-icon" {...(live && !foreground && isRunningShell(activity)
          ? { role: 'img', 'aria-label': t(language, 'agent.tool.shell.running') } : {})}><AchbitShellIcon name={command || process ? 'terminal' : isFileMutationOperation(tool?.operation) ? 'compose' : tool?.operation?.startsWith('fs.') ? 'artifact' : 'tool'} /></span>
        {command && success && <span>{t(language, 'agent.tool.shell.ran')}</span>}
        <strong>{command && expanded ? command.split(/\r?\n/, 1)[0] : !command && isPendingShell(activity) && !tool?.shellIntents?.length
          ? '$ ' + shellCommandPreview(activity) : toolActivitySummary(activity, language)}</strong>
        {command ? !expanded && (shellState || !success) && <span data-shell-status={shellState ?? 'agent.tool.shell.incomplete'} className={needsApproval ? 'local-agent__shell-approval' : undefined}>
          {shellState ? t(language, shellState) : outcome}
          {live && foreground && activity.status === 'active' && !stopping && <ToolElapsed startedAt={activity.startedAt} output={liveOutput} language={language} />}
        </span> : <>
          {activity.status !== 'completed' && !activity.notExecuted && <span>{stopping && canStop ? t(language, 'agent.tool.shell.stopping')
            : activity.status === 'cancelled' && process ? t(language, 'agent.tool.shell.stopped')
              : batchRejectionStatus(activity, language) ?? toolActivityStatus(activity.status, language)}</span>}
          {process?.delivery && <span data-process-delivery={process.delivery}>{t(language, `agent.tool.delivery.${process.delivery}`)}
            {process.delivery === 'pending' && waitingForApproval && <> · {t(language, 'agent.tool.delivery.approval')}</>}
          </span>}
          {live && activity.status === 'active' && activity.startedAt && <ToolElapsed startedAt={activity.startedAt} language={language} />}
        </>}
        <span className="local-agent__tool-entry-chevron" aria-hidden="true">
          <AchbitShellIcon name="chevronRight" />
        </span>
      </button>
      {canStop && <button {...identity.action('stop', 'click')} type="button" className="local-agent__tool-stop"
        aria-label={t(language, stopping ? 'agent.tool.shell.stopping' : 'agent.tool.shell.stop')}
        disabled={stopping} onClick={() => void stop()}>
        <AchbitShellIcon name={stopping ? 'spinner' : 'stop'} className={stopping ? 'local-agent__run-status-spinner' : undefined} />
        {!stopping && <span className="local-agent__tool-stop-hint" aria-hidden="true">{t(language, 'agent.tool.shell.stop')}</span>}
      </button>}
      </div>}</UiRegion>
      {stopError && <small className="local-agent__tool-error" role="alert">{stopError}</small>}
      {expanded && (
        <UiPluginSlotView slot="tool.result" input={{ kind: 'tool.result', activity, toolId: tool?.operation ?? activity.label, locale: language, theme }}>
        <div className={`local-agent__tool-entry-details${filePath ? ' local-agent__tool-entry-details--file' : ''}`}>
          {command ? <ShellHistoryPanel command={command} language={language} status={outcome} live={live && activity.status === 'active'}
            success={success} problem={problem} error={errorSummary} stdout={visibleOutput?.stdout} stderr={visibleOutput?.stderr}
            truncated={shellSummary?.truncated || receiptOnly?.truncated || (!savedOutput && liveOutput?.truncated)}
            elapsed={live && activity.status === 'active' && activity.startedAt
              ? <ToolElapsed startedAt={activity.startedAt} output={liveOutput} language={language} /> : undefined}
            pending={deferred && !savedOutput && (detail.error
              ? <div role="alert">{detail.error} <button type="button" onClick={deferred.output.retry}>{t(language, 'achbitGui.statusAction.retry')}</button></div>
              : <small role="status">{t(language, 'agent.tool.detail.loading')}</small>)}>
            {information}
            {commandResult && <div className="local-agent__shell-result-meta">
              {commandResult.exitCode != null && <span>{t(language, 'agent.tool.shell.exit', { code: commandResult.exitCode })}</span>}
              <span>{t(language, 'agent.tool.shell.duration', { duration: commandResult.durationMs })}</span>
            </div>}
          </ShellHistoryPanel> : <>
          {information}
          {process?.result && <div className="local-agent__shell-result-meta">
            <span>{t(language, 'agent.tool.shell.exit', {code: process.result.exitCode ?? t(language, 'agent.tool.shell.noExitCode')})}</span>
            <span>{t(language, 'agent.tool.shell.duration', {duration: process.result.durationMs})}</span>
            {process.result.timedOut && <span>{t(language, 'agent.tool.shell.timedOut')}</span>}
          </div>}
          {(liveOutput || isPendingShell(activity)) && <ShellLiveOutput output={liveOutput} language={language} />}
          </>}
        </div>
        </UiPluginSlotView>
      )}
    </div>
  );
};

export function toolGroupSummary(
  activities: ActivityProjection[],
  language: UiLanguage,
  blocks: readonly HostedBlock[] = [],
): string {
  // Only use the past tense when every represented operation completed.
  const completed = activities.every(activity => activity.status === 'completed') && blocks.every(block => block.status === 'completed');
  const descriptions: string[] = [];
  const describe = (kind: string) => descriptions.push(t(language, `agent.tool.summary.${completed ? '' : 'action.'}${kind}`));
  const operations = activities.map(activity => activity.tool?.operation ?? (activity.kind === 'tool' ? activity.label : ''));
  if (operations.some(operation => operation === 'plugin.search' || operation === 'plugin.activate')) describe('loaded');
  if (operations.some(operation => ['fs.read', 'fs.list', 'fs.search'].includes(operation))) describe('read');
  if (operations.some(isFileMutationOperation)) describe('edited');
  if (operations.some(operation => ['bash', 'powershell', 'process.start'].includes(operation))) describe('ran');
  if (blocks.length || activities.some(activity => activity.kind === 'providerHosted')) describe('searched');
  if (activities.some(activity => activity.kind === 'agent')) describe('agents');
  if (activities.some(activity => activity.kind === 'approval')) describe('permissions');
  if (activities.some(activity => activity.tool?.computer)) describe('computer');
  if (!descriptions.length) describe('other');
  return descriptions.join(t(language, 'agent.tool.shell.separator'));
}

export function toolActivitySummary(activity: ActivityProjection, language: UiLanguage): string {
  if (activity.tool?.computer) return computerActivitySummary(activity.tool.computer, language);
  if (activity.kind === 'providerHosted' && activity.providerHosted) {
    return providerHostedSummary(activity.providerHosted, activity.status, language);
  }
  const operation = activity.tool?.operation ?? activity.label;
  const target = activity.tool?.resources[0]?.label;
  const command = historyShellCommand(activity);
  if (command !== undefined) return command;
  if (batchConflictRole(activity)) return operation;
  if (activity.notExecuted) return `${operation} · ${notExecutedStatus(activity, language)}`;
  if (activity.status === 'requested' || activity.status === 'waiting') {
    return t(language, `agent.tool.summary.${activity.status}One`, { operation });
  }
  if (target && activity.status === 'active') {
    if (operation === 'fs.search') return t(language, 'agent.tool.activity.searching', { path: target });
    if (operation === 'fs.edit') return t(language, 'agent.tool.activity.editing', { path: target });
    if (operation === 'fs.read') return t(language, 'agent.tool.activity.reading', { path: target });
  }
  if (activity.status === 'completed') {
    if (operation === 'fs.search' && target) return t(language, 'agent.tool.activity.searched', { path: target });
    if (operation === 'fs.delete' && target) {
      return t(language, 'agent.tool.activity.deletedPath', { path: target });
    }
    if (isFileMutationOperation(operation) && target) {
      return t(language, 'agent.tool.activity.editedPath', { path: target });
    }
    if (operation === 'fs.read' && target) {
      return t(language, 'agent.tool.activity.readPath', { path: target });
    }
    return t(language, 'agent.tool.summary.usedOne', { operation });
  }
  if (['failed', 'denied', 'rejected', 'indeterminate', 'cancelled'].includes(activity.status)) {
    return t(language, 'agent.tool.activity.didNotComplete', {
      operation,
      target: target ? ` · ${target}` : '',
    });
  }
  return t(language, 'agent.tool.activity.runningOperation', {
    operation,
    target: target ? ` · ${target}` : '',
  });
}

function batchRejectionStatus(activity: ActivityProjection, language: UiLanguage): string | undefined {
  const role = batchConflictRole(activity);
  if (role) return t(language, `agent.tool.batchConflict.${role}`);
}

function notExecutedStatus(activity: ActivityProjection, language: UiLanguage): string {
  if (activity.notExecuted?.reason === 'approvalRequired') return t(language, 'agent.tool.notExecuted.approvalRequired');
  if (activity.notExecuted?.reason === 'dependencyPending') return t(language, 'agent.tool.shell.dependencyPending');
  return t(language, activity.notExecuted?.reason === 'cancelled'
    ? 'agent.tool.notExecuted.cancelled' : 'agent.tool.notExecuted.dependencyFailed');
}

function providerHostedSummary(hosted: ProviderHostedActivityProjection, status: ActivityProjection['status'], language: UiLanguage): string {
  const target = providerHostedActionTarget(hosted.action);
  const state = status === 'completed' ? 'completed'
    : ['failed', 'denied', 'indeterminate', 'cancelled'].includes(status) ? 'didNotComplete' : 'active';
  return target ? t(language, `agent.providerHosted.summary.${state}Target`, { target })
    : t(language, `agent.providerHosted.summary.${state}`);
}

function providerHostedActionType(action: Record<string, unknown> | undefined): string {
  return typeof action?.type === 'string' ? action.type : '';
}

function providerHostedActionTarget(action: Record<string, unknown> | undefined): string {
  if (!action) return '';
  if (Array.isArray(action.queries)) {
    const queries = action.queries.filter((query): query is string => (
      typeof query === 'string' && query.length > 0
    ));
    if (queries.length > 0) return queries.join(' · ');
  }
  for (const field of ['query', 'url', 'pattern']) {
    const value = action[field];
    if (typeof value === 'string' && value) return value;
  }
  return '';
}

function isFileMutationOperation(operation: string | undefined): boolean {
  return operation !== undefined && [
    'fs.write',
    'fs.edit',
    'fs.delete',
  ].includes(operation);
}

function toolActivityStatus(
  status: ActivityProjection['status'],
  language: UiLanguage,
): string {
  return t(language, `agent.tool.status.${status}`);
}
