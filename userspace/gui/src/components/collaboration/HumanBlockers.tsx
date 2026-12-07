import type { CollaborationSnapshot } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, DisclosureSummary, UiIcon } from '../../ui-components';
import type { ProjectAttemptTarget } from '../local-agent/readerState';
import { attentionRows } from './attemptPresentation';

export function HumanBlockers({snapshot,language,open}:{snapshot:CollaborationSnapshot;language:UiLanguage;open(target:ProjectAttemptTarget):void}) {
  const {human,managed,history}=attentionRows(snapshot,language);
  if (!human.length && !managed.length && !history.length) return null;
  const zh=language==='zh-CN';
  const items=(rows:typeof human)=>rows.map(({task,target,headline,subject,reason})=>{
    const name=snapshot.members.find(m=>m.id===task.memberId)?.name;
    return <Button key={target.attemptId+target.anchor} className="project-blocker" size="compact"
      data-blocker-attempt={target.attemptId} data-blocker-region={target.anchor} onClick={()=>open(target)}>
      <UiIcon name="activity" size={14}/><span><strong>{headline}</strong>
        {(name || subject) && <small>{[name,subject].filter(Boolean).join(' · ')}</small>}
        {reason && <small>{reason}</small>}</span><UiIcon name="chevronRight" size={12}/>
    </Button>;
  });
  return <div className="project-blockers">
    {!!human.length && <section aria-label={zh?'需要你决定':'Needs your decision'}><h3>{zh?'需要你决定':'Needs your decision'} <small>{human.length}</small></h3>{items(human)}</section>}
    {!!managed.length && <details><DisclosureSummary>{zh?'团队处理中':'Team handling'} · {managed.length}</DisclosureSummary>{items(managed)}</details>}
    {!!history.length && <details><DisclosureSummary>{zh?'历史故障与排查结论':'Past failures and findings'} · {history.length}</DisclosureSummary>{items(history)}</details>}
  </div>;
}
