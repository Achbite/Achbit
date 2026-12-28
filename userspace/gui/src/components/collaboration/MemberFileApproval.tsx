import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { useRef, useState } from 'react';
import type { CollaborationFileApproval, CollaborationFileApprovalSummary } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { decideFileApproval } from '../../services/collaboration';
import { Button, DisclosureSummary } from '../../ui-components';
import { projectText } from './projectView';
import { TeamDecision, TeamDecisionRow } from './TeamDecision';

import type { ProjectAttemptTarget as Target } from '../local-agent/readerState';

export function FileApprovalNotices({rows, name, open, language, subject}:{
  rows: CollaborationFileApprovalSummary[]; name(id:string):string; open(target:Target):void; language:UiLanguage;
  subject?(taskId:string):string | undefined;
}) {
  const tr=projectText(language);
  const attempts=new Map<string,{row:CollaborationFileApprovalSummary; count:number}>();
  for (const row of rows) {
    if (row.state!=='human') continue;
    const key=JSON.stringify([row.taskId,row.attemptId]);
    const group=attempts.get(key);
    if (group) group.count+=1;
    else attempts.set(key,{row,count:1});
  }
  return <>{Array.from(attempts,([key,{row,count}])=>
    <TeamDecisionRow key={key} icon="shield" source={[name(row.memberId),subject?.(row.taskId)].filter(Boolean).join(' · ')}
      aria-label={tr('file.notice',{name:name(row.memberId),n:count})}
      onClick={()=>open({taskId:row.taskId,attemptId:row.attemptId,anchor:`file:${row.approvalId}`})}>
      <span role="alert">{tr('file.pending')}{count>1 && ` · ${count}`}</span>
    </TeamDecisionRow>)}</>;
}

export function MemberFileApproval({record,language,projectId,scopeSessionId,refresh,memberName}:{
  record:CollaborationFileApproval; language:UiLanguage; projectId:string; scopeSessionId:string; refresh():void;
  memberName?:string;
}) {
  const tr=projectText(language);
  const [result,setResult]=useState<CollaborationFileApproval|null>(null);
  const [error,setError]=useState('');
  const [busy,setBusy]=useState(false);
  const requestIds=useRef<Partial<Record<'allow'|'deny',string>>>({});
  const current=record.state==='human' && result?.approvalId===record.approvalId ? result : record;
  async function decide(decision:'allow'|'deny') {
    if (busy || current.state!=='human') return;
    const requestId=requestIds.current[decision] ??= crypto.randomUUID();
    setBusy(true);
    setError('');
    try {
      const reply=await decideFileApproval({action:'file.decide', projectId, scopeSessionId,
        memberId:record.memberId,taskId:record.taskId,attemptId:record.attemptId,approvalId:record.approvalId,decision,requestId});
      setResult(reply);
    } catch(cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
      refresh();
    }
  }
  const filename=current.target.split(/[\\/]/).filter(Boolean).at(-1) || current.target;
  const pending=current.state==='human';
  const path=<code dir="ltr">{current.target}</code>;
  return <TeamDecision icon="shield" source={memberName} title={pending ? tr('file.prompt',{filename}) : tr('file.write')}
    data-file-approval={record.approvalId} data-attempt-anchor={`file:${record.approvalId}`} tabIndex={-1}
    actions={pending && <>
      <Button size="compact" disabled={busy} onClick={()=>void decide('deny')}>{tr('file.deny')}</Button>
      <Button size="compact" variant="primary" className="local-agent__decision-allow" disabled={busy} onClick={()=>void decide('allow')}>{tr('file.allow')}</Button>
    </>}>
    {current.reason && <p>{current.reason}</p>}
    {pending && current.authority==='model' && current.note && current.note!==current.reason &&
      <p>{current.note.startsWith('review_unavailable:') ? tr('file.reviewUnavailable') : tr('file.reviewReason',{reason:current.note})}</p>}
    {pending && typeof current.preview==='string'
      ? <details className="local-agent__decision-command team-write-path">
          <DisclosureSummary title={tr('file.preview')}>{path}</DisclosureSummary>
          <pre>{current.preview}</pre>
        </details>
      : <pre className="local-agent__decision-command">{path}</pre>}
    {!pending && <p role={current.state==='failed'?'alert':'status'}>{tr('file.state.'+current.state)}</p>}
    {!pending && current.note && current.note!=='written' && <p>{current.note}</p>}
    {error && <CollaborationErrorNotice language={language} error={error}/>}
  </TeamDecision>;
}
