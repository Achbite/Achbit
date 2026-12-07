import { useEffect, useState } from 'react';
import type { ArtifactProjection, SessionProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { UiRegion } from '../../ui-plugins/UiRegion';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { useDisplayedConversation } from '../../components/local-agent/ConversationDisplayProvider';
import { useAgentDeliveries } from '../../components/local-agent/useAgentDeliveries';
import { AgentOverview } from '../../components/local-agent/AgentOverview';
import { ArtifactLinks } from '../../components/local-agent/ArtifactLinks';
import { MarkdownInline } from '../../components/local-agent/BufferedMarkdown';
import { requestWorkspacePreview } from '../../components/local-agent/readerState';
import { DraftProjectWorkspace, ProjectWorkspace, type ProjectSetupAction } from '../../components/collaboration/ProjectWorkspace';
import type { ProjectWorkTarget } from '../../components/local-agent/readerState';
import { ProjectWorkSummary } from '../../components/collaboration/CollaborationControl';
import { TaskProgressCard, OutputListCard } from './WorkbenchContextCards';
import { ProjectRail } from './ProjectRail';

export function ConversationTasks({ language, items, ended }: {
  language: UiLanguage; items: NonNullable<SessionProjection['todoList']>['items']; ended: boolean;
}) {
  return <TaskProgressCard language={language} rows={items.map(item => {
    const interrupted = ended && item.status === 'inProgress';
    return { text: <MarkdownInline>{item.text}</MarkdownInline>, status: interrupted ? 'pending' : item.status,
      label: t(language, interrupted ? 'achbitGui.tasks.lastInProgress' : `achbitGui.tasks.status.${item.status}`) };
  })} note={ended && items.some(item => item.status !== 'completed') ? t(language, 'achbitGui.tasks.endedRemaining') : undefined} />;
}

export default function AchbitTaskPanel({ active, language, projection, collaborationProjectId = null, showContextRail = true, onInspect }: {
  active: boolean; language: UiLanguage; projection: SessionProjection | null;
  collaborationProjectId?: string | null; showContextRail?: boolean; onInspect?(key: string | undefined): void;
}) {
  const display = useDisplayedConversation();
  const [showAllArtifacts, setShowAllArtifacts] = useState(false);
  const childDeliveries = useAgentDeliveries(active ? projection : null);
  const sessionId = useLocalAgentStore(s => s.sessionId);
  const [expanded, setExpanded] = useState<ProjectWorkTarget | null>(() => collaborationProjectId ? { projectId: collaborationProjectId } : null);
  const [setupAction, setSetupAction] = useState<ProjectSetupAction>();
  const [focusOnOpen, setFocusOnOpen] = useState(false);
  const inspected = expanded?.attempt?.attemptId;
  useEffect(() => { onInspect?.(inspected); return () => onInspect?.(undefined); }, [inspected, onInspect]);
  // Preserve the Session's delivery versions, ordering and originating file identities.
  const artifacts = [...new Map([...display.artifacts, ...childDeliveries.artifacts].map(artifact => [artifact.artifactId, artifact])).values()];
  const waitingForChildren = !!projection?.agentTasks?.some(task => task.childRunId) && childDeliveries.sessionId !== sessionId;
  const todoList = projection?.todoList;
  const todoRun = projection?.tokenUsageHistory.find(run => run.runId === todoList?.runId);
  function closeProject() {
    setExpanded(null);
    setSetupAction(undefined);
    requestAnimationFrame(() => document.getElementById('project-work-open')?.focus());
  }
  if (expanded) return <ProjectRail language={language}>
    {sessionId ? <ProjectWorkspace project={expanded} parentSessionId={sessionId} language={language} active={active}
      initialSetup={setupAction} focusOnOpen={!!setupAction || focusOnOpen} onClose={closeProject} onNavigate={setExpanded} />
      : <DraftProjectWorkspace projectId={expanded.projectId} language={language} onSetup={setSetupAction} onClose={closeProject} />}
  </ProjectRail>;
  return <aside className="achbit-gui-context-panel">
    {showContextRail && <UiRegion slot="task.panel" data={{ kind: 'tasks', todoList: todoList ?? null, run: todoRun ?? null }}>
      <ConversationTasks language={language} items={todoList?.items ?? []} ended={Boolean(todoRun?.outcome)} />
    </UiRegion>}
    <ProjectWorkSummary active={active} language={language} onOpen={projectId => { setFocusOnOpen(true); setExpanded({ projectId }); }} />
    {showContextRail && <><UiRegion slot="artifact.panel" data={{ kind: 'artifacts', artifacts, expanded: showAllArtifacts }} actions={{ setExpanded: setShowAllArtifacts }}>
      <ConversationOutputs key={sessionId} artifacts={artifacts} language={language}
        loading={waitingForChildren} expanded={showAllArtifacts} onExpandedChange={setShowAllArtifacts}
        onOpen={(workspaceId, path) => requestWorkspacePreview(sessionId!, workspaceId, path)} />
    </UiRegion>
    {childDeliveries.error && <p role="alert" className="local-agent__resource-error">{childDeliveries.error}</p>}
    {projection && <AgentOverview projection={projection} language={language} />}</>}
  </aside>;
}

export function ConversationOutputs({ artifacts, language, expanded, onExpandedChange, onOpen, loading = false }: {
  loading?: boolean; artifacts: readonly ArtifactProjection[]; language: UiLanguage; expanded: boolean; onExpandedChange(value: boolean): void;
  onOpen(workspaceId: string, logicalPath: string): Promise<void>;
}) {
  return <OutputListCard language={language} expanded={expanded} canExpand={!loading && artifacts.length > 3} onExpandedChange={onExpandedChange}>
    {loading ? <p role="status" className="achbit-gui-task-list-card__empty">{language === 'zh-CN' ? '正在读取产出…' : 'Loading outputs…'}</p>
      : artifacts.length === 0 ? <p className="achbit-gui-task-list-card__empty">{t(language, 'achbitGui.outputs.empty')}</p>
      : <ArtifactLinks location="outputs" artifacts={expanded ? artifacts : artifacts.slice(0, 3)} onOpen={onOpen} />}
  </OutputListCard>;
}
