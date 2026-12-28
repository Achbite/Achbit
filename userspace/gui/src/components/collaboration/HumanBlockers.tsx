import type { CollaborationSnapshot } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import type { ProjectAttemptTarget } from '../local-agent/readerState';
import { attentionRows, presentAssignment } from './attemptPresentation';
import { FileApprovalNotices } from './MemberFileApproval';
import { TeamDecision, TeamDecisionRow } from './TeamDecision';

export function HumanBlockers({snapshot,language,open}:{snapshot:CollaborationSnapshot;language:UiLanguage;open(target:ProjectAttemptTarget):void}) {
  const {human}=attentionRows(snapshot,language);
  const files=snapshot.pendingFileApprovals ?? [];
  if (!human.length && !files.some(row=>row.state==='human')) return null;
  const name=(id:string)=>snapshot.members.find(m=>m.id===id)?.name ?? '';
  return <TeamDecision className="project-blockers" icon="subagents"
    title={t(language, 'collaboration.humanBlockers.needsYourDecision')} source={t(language,'collaboration.project')}>
    <div className="local-agent__question-options">
      {human.map(({task,target,headline,subject})=>
        <TeamDecisionRow key={target.attemptId+target.anchor} icon={target.anchor==='review'?'artifact':'warning'}
          source={[name(task.memberId),subject].filter(Boolean).join(' · ')}
          data-blocker-attempt={target.attemptId} data-blocker-region={target.anchor} onClick={()=>open(target)}>
          {headline}
        </TeamDecisionRow>)}
      <FileApprovalNotices rows={files} name={name} open={open} language={language} subject={id=>{
        const task=snapshot.tasks.find(row=>row.id===id);
        return task && presentAssignment(task,language).heading;
      }}/>
    </div>
  </TeamDecision>;
}
