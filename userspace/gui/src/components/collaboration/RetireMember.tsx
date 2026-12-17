import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import {presentAssignment} from './attemptPresentation';
import {useState, useRef} from 'react';
import type {CollaborationMember, CollaborationSnapshot, MemberRetirementPolicy, MemberRetirementReceipt} from '@achbit/protocol';
import type {UiLanguage} from '../../i18n';
import {Button, DisclosureSummary, NativeSelect, ToggleSwitch} from '../../ui-components';
import {collaboration} from '../../services/collaboration';
import {projectText} from './projectView';

export function RetireMember({member,snapshot,language,refresh}: {
  member:CollaborationMember; snapshot:CollaborationSnapshot; language:UiLanguage; refresh():void;
}) {
  const tr=projectText(language);
  const [policy,setPolicy]=useState<MemberRetirementPolicy>('whenIdle');
  const [successor,setSuccessor]=useState('');
  const [remember,setRemember]=useState(false);
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState('');
  const [result,setResult]=useState<MemberRetirementReceipt|null>(null);
  const requests=useRef(new Map<string,string>());
  async function retire(){
    if(!snapshot.scopeSessionId || busy)return;
    const key=JSON.stringify([member.revision,policy,successor,remember]);
    const request=requests.current.get(key)??crypto.randomUUID();
    requests.current.set(key,request);setBusy(true);setError('');
    try {
      const next=await collaboration.retireMember(snapshot.projectId,snapshot.scopeSessionId,member,policy,request,successor||undefined,remember);
      setResult(next);
      if(next.state==='blocked')requests.current.delete(key);
      else refresh();
    } catch(e){setError(String(e));}
    finally {setBusy(false);}
  }
  return <details className="project-member-section project-retire"><DisclosureSummary>{tr('retireMember')}</DisclosureSummary>
    <NativeSelect aria-label={tr('retireMember')} value={policy} onChange={e=>setPolicy(e.target.value as MemberRetirementPolicy)}>
      {(['whenIdle','afterCurrent','stop'] as const).map(v=><option key={v} value={v}>{tr('retire.'+v)}</option>)}
    </NativeSelect>
    <label>{tr('retire.successor')}<NativeSelect value={successor} onChange={e=>setSuccessor(e.target.value)}>
      <option value="">—</option>{snapshot.members.filter(m=>m.id!==member.id && m.enabled && (!m.lifecycle||m.lifecycle==='active')).map(m=><option key={m.id} value={m.id}>{m.name}</option>)}
    </NativeSelect></label>
    <label className="project-check"><ToggleSwitch checked={remember} onChange={e=>setRemember(e.target.checked)}/>{tr('rememberTeam')}</label>
    <Button size="compact" disabled={busy} onClick={()=>void retire()}>{tr('retireMember')}</Button>
    {error && <CollaborationErrorNotice language={language} error={error}/>}
    {result && <div role="status">{result.state==='retired'?tr('retire.done'):result.state==='blocked'?'':tr('retire.pending')}
       {result.affectedAttempts.map(a=>{
        const task=snapshot.tasks.find(t=>t.id===a.taskId);
        return <p key={a.attemptId}>{tr('retire.active')} · {task ? presentAssignment(task,language).heading : tr('problem.readTask')} · {tr(a.status)}</p>;
      })}
      {result.pendingDependencies.map(d=>{
        const label=['report','route','rule','decision','failureReviewer'].includes(d.kind) ? tr('problem.'+(d.kind==='failureReviewer'?'reviewer':d.kind)) : tr('problem.transfer');
        const subject=snapshot.members.find(m=>m.id===d.id)?.name || snapshot.rules.find(r=>r.id===d.id)?.name;
        return <details key={d.kind+d.id}><DisclosureSummary>{[label,subject].filter(Boolean).join(' · ')}</DisclosureSummary><code>{d.id}</code></details>;
      })}
    </div>}
  </details>;
}
