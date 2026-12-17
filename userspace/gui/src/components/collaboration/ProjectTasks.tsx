import type { CollaborationSnapshot, CollaborationTask } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, DisclosureSummary, PanelHeader, UiIcon } from '../../ui-components';
import type { ProjectWorkTarget } from '../local-agent/readerState';
import { presentAssignment, reviewLabel } from './attemptPresentation';
import { effectiveAttemptModel, projectText } from './projectView';

export function ProjectTasks({ snapshot, language, open }: {
  snapshot: CollaborationSnapshot; language: UiLanguage;
  open(target: NonNullable<ProjectWorkTarget['attempt']>): void;
}) {
  const tr = projectText(language);
  if (!snapshot.tasks.length) return null;
  const names = new Map([...snapshot.retiredMembers ?? [], ...snapshot.members].map(member => [member.id, member.name]));
  const tasks = new Map(snapshot.tasks.map(task => [task.id, task]));
  const current: CollaborationTask[] = [], finished: CollaborationTask[] = [];
  for (const task of snapshot.tasks) {
    const pending = task.attempts.at(-1)?.review?.status === 'pending';
    (pending || ['queued', 'waiting', 'running'].includes(task.status) ? current : finished).push(task);
  }

  function row(task: CollaborationTask) {
    const attempt = task.attempts.at(-1);
    const review = attempt?.review?.status === 'pending';
    const title = presentAssignment(task, language).heading;
    const dependencies = task.dependsOn.map(id => {
      const before = tasks.get(id);
      return before ? presentAssignment(before, language).heading : id;
    });
    const receipt = attempt?.review;
    const status = tr(receipt?.status === 'pending' ? reviewLabel(task, receipt) : task.status);
    return <details className="project-task" key={task.id}>
      <DisclosureSummary>
        <span className="project-task-title">
          <strong title={title}>{title}</strong>
          <small>{names.get(task.memberId) ?? task.memberId} · {status}</small>
        </span>
      </DisclosureSummary>
      <div className="project-task-detail">
        {task.deliverTo && <small>{tr('deliverTo')} · {names.get(task.deliverTo) ?? task.deliverTo}</small>}
        {dependencies.length > 0 && <small>{tr('dependsOn')} · {dependencies.join(language === 'zh-CN' ? '、' : ', ')}</small>}
        {attempt && <>
          <small>{tr('assignedModels', { models: effectiveAttemptModel(attempt) || tr('runtimeDefault') })}</small>
          <Button size="compact" variant="secondary" onClick={() => open({taskId:task.id, attemptId:attempt.id,
            ...(review ? {anchor:'review' as const} : {})})}>
            {tr(review ? 'viewDelivery' : 'executionHistory')}<UiIcon name="chevronRight" size={12}/>
          </Button>
        </>}
      </div>
    </details>;
  }
  return <section className="project-panel project-tasks">
    <PanelHeader><h3>{tr('teamTasks')} <small className="project-count">{current.length}</small></h3></PanelHeader>
    {current.map(row)}
    {finished.length > 0 && <details className="project-finished-tasks">
      <DisclosureSummary>{tr('pastTasks')} · {finished.length}</DisclosureSummary>
      {finished.map(row)}
    </details>}
  </section>;
}
