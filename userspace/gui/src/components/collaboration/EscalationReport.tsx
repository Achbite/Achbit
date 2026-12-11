import { useEffect, useState } from 'react';
import type { CollaborationSupervision } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { collaboration } from '../../services/collaboration';
import { ReadingMarkdown } from '../local-agent/BufferedMarkdown';
import { DisclosureSummary } from '../../ui-components';
import { CollaborationErrorNotice } from './CollaborationErrorNotice';
import { projectText } from './projectView';

export function EscalationReport({projectId,scopeSessionId,supervision,language}:{
  projectId:string;scopeSessionId:string;supervision:CollaborationSupervision;language:UiLanguage;
}) {
  const {escalationMessageId,escalationDeliveryId,coordinatorId}=supervision;
  const [open,setOpen]=useState(false);
  const [revision,refresh]=useState(0);
  const [text,setText]=useState<string>();
  const [error,setError]=useState('');
  const tr=projectText(language);
  useEffect(()=>{
    if (!open || !escalationMessageId) return;
    const controller=new AbortController();
    setText(undefined);setError('');
    void collaboration.busDetail(projectId,scopeSessionId,{messageId:escalationMessageId},controller.signal).then(detail=>{
      if (controller.signal.aborted) return;
      if (detail.payload.type!=='failure.escalated' || typeof detail.payload.text!=='string' ||
        !detail.deliveries.some(d=>d.deliveryId===escalationDeliveryId && d.recipientId===coordinatorId)) {
        throw Error('collaboration_bus_detail_mismatch');
      }
      setText(detail.payload.text);
    }).catch(cause=>{if (!controller.signal.aborted) setError(String(cause));});
    return ()=>controller.abort();
  },[open,revision,projectId,scopeSessionId,escalationMessageId,escalationDeliveryId,coordinatorId]);
  return <details onToggle={e=>{if(e.target===e.currentTarget)setOpen(e.currentTarget.open);}}>
    <DisclosureSummary>{language==='zh-CN'?'查看专职复核员的上报':'Read the specialist’s report'}</DisclosureSummary>
    {open && (error ? <CollaborationErrorNotice language={language} error={error} onRetry={()=>refresh(n=>n+1)}/> :
      text===undefined ? <p role="status">{tr('loading')}</p> : <ReadingMarkdown text={text}/>)}
  </details>;
}
