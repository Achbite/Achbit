import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { useRef, useState } from 'react';
import type { CollaborationFileApproval, CollaborationFileApprovalSummary } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { decideFileApproval } from '../../services/collaboration';
import { Button, DisclosureSummary } from '../../ui-components';
import { projectText } from './projectView';

import type { ProjectAttemptTarget as Target } from '../local-agent/readerState';

export function FileApprovalNotices({rows, name, open, language}:{
  rows: CollaborationFileApprovalSummary[]; name(id:string):string; open(target:Target):void; language:UiLanguage;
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
  return <>{Array.from(attempts,([key,{row,count}])=><div role="alert" key={key}>
    <Button size="compact" onClick={()=>open({taskId:row.taskId,attemptId:row.attemptId,anchor:`file:${row.approvalId}`})}>
      {tr('file.notice',{name:name(row.memberId),n:count})}
    </Button>
  </div>)}</>;
}

export function MemberFileApproval({record,language,projectId,scopeSessionId,refresh}:{
  record:CollaborationFileApproval; language:UiLanguage; projectId:string; scopeSessionId:string; refresh():void;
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
  return <article className="project-tool-record" data-file-approval={record.approvalId} data-attempt-anchor={`file:${record.approvalId}`} tabIndex={-1}>
    <strong>{tr('file.write')} · <bdi>{current.target.split(/[\\/]/).filter(Boolean).at(-1) || current.target}</bdi></strong>
    {current.state==='human' && <p><code dir="ltr">{current.target}</code></p>}
    <p role={current.state==='failed'?'alert':'status'}>{tr('file.state.'+current.state)} · {tr('file.bytes',{n:current.bytes})}</p>
    {current.reason && <p>{current.reason}</p>}
    {current.note && current.note!=='written' && <details><DisclosureSummary>{tr('problem.reviewNote')}</DisclosureSummary><p>{current.note}</p></details>}
    {typeof current.preview==='string' && <details><DisclosureSummary>{tr('file.preview')}</DisclosureSummary>
      <pre>{current.preview}</pre></details>}
    {current.state==='human' && <div className="project-actions">
      <Button size="compact" disabled={busy} onClick={()=>void decide('allow')}>{tr('file.allow')}</Button>
      <Button size="compact" disabled={busy} onClick={()=>void decide('deny')}>{tr('file.deny')}</Button>
    </div>}
    {error && <CollaborationErrorNotice language={language} error={error}/>}
    <details><DisclosureSummary>{tr('file.details')}</DisclosureSummary>
      <dl className="project-fields">
        <dt>{tr('problem.filePath')}</dt><dd><code dir="ltr">{current.target}</code></dd>
        {current.authority && <><dt>{tr('problem.authority')}</dt><dd>{current.authority==='user' ? tr('problem.deciderUser') : current.authority==='model' ? tr('problem.deciderModel') : current.authority==='policy' ? tr('problem.deciderPolicy') : current.authority}</dd></>}
        <dt>{tr('problem.approvalId')}</dt><dd><code>{current.approvalId}</code></dd>
        <dt>{tr('problem.requestId')}</dt><dd><code>{current.requestId}</code></dd>
        <dt>SHA-256</dt><dd><code>{current.sha256}</code></dd>
        {current.originalSha256 && <><dt>{tr('file.original')}</dt><dd><code>{current.originalSha256}</code></dd></>}
      </dl>
    </details>
  </article>;
}
