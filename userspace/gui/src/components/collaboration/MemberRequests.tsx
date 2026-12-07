import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import {failureSummary} from './attemptPresentation';
import {projectText} from './projectView';
import React, { useCallback, useEffect, useState } from 'react';
import type { UiLanguage } from '../../i18n';
import { Button, DisclosureSummary } from '../../ui-components';
import { readMemberRequest, type RequestDetail, type RequestInput, type RequestList, type RequestTarget } from '../../services/collaboration';

type Props={target:RequestTarget;run:string;session:string;status:string;language:UiLanguage};
type Query=Parameters<typeof readMemberRequest>[0];
const labels={
  'zh-CN':{requests:'模型请求',empty:'此尝试暂无模型请求记录。',loading:'正在读取…',previous:'较早请求',latest:'最新请求',id:'请求 ID',model:'请求模型',profile:'模型配置',missing:'未留存',source:'来源分区',input:'输入消息',tools:'输出工具调用',older:'上一页',more:'下一页',body:'消息正文',noBody:'仅留存消息结构。',refresh:'刷新',retry:'重试',awaitingSettlement:'尚无结算记录',completed:'完成',failed:'失败',cancelled:'已取消',indeterminate:'执行结果待确认'},
  'en-US':{requests:'Model requests',empty:'No model requests recorded for this attempt.',loading:'Loading…',previous:'Earlier requests',latest:'Latest requests',id:'Request ID',model:'Requested model',profile:'Model profile',missing:'Not recorded',source:'Source partitions',input:'Input messages',tools:'Output tool calls',older:'Previous page',more:'Next page',body:'Message body',noBody:'Only the message structure was recorded.',refresh:'Refresh',retry:'Retry',awaitingSettlement:'Settlement not recorded',completed:'Completed',failed:'Failed',cancelled:'Cancelled',indeterminate:'Outcome indeterminate'},
} as const;
type Labels=typeof labels[UiLanguage];
type Identity={language:UiLanguage;target:RequestTarget;run:string;session:string};
function useRead<T extends RequestList|RequestDetail|RequestInput>(query:Query|null,identity:Identity,revision:number|string){
  const key=JSON.stringify(query);
  const [state,set]=useState<{key:string;value?:T;error?:string;revision:number|string}>();
  const {run,session}=identity;
  useEffect(()=>{
    if(key==='null')return;
    const controller=new AbortController();
    void readMemberRequest<T>(JSON.parse(key) as Query,controller.signal).then(value=>{
      if(controller.signal.aborted)return;
      if(value.sessionId!==session || value.runId!==run)throw Error('collaboration_request_run_mismatch');
      set({key,value,revision});
    }).catch(error=>{if(!controller.signal.aborted)set({key,error:String(error),revision});});
    return ()=>controller.abort();
  },[key,revision,run,session]);
  return state?.key===key && state.revision===revision ? state : undefined;
}
function statusLabel(t:Labels,status:string){return status in t?t[status as keyof Labels]:t.indeterminate;}
function InputBody({identity,id,index,t}:{identity:Identity;id:string;index:number;t:Labels}){
  const [open,setOpen]=useState(false);
  const [offset,setOffset]=useState(0);
  const [retry,setRetry]=useState(0);
  const data=useRead<RequestInput>(open?{...identity.target,action:'attempt.request.read',providerRequestId:id,messageIndex:index,offset}:null,identity,retry);
  return <details onToggle={e=>{if(e.target===e.currentTarget)setOpen(e.currentTarget.open);}}><DisclosureSummary>{t.body}</DisclosureSummary>{open && (
    data?.error?<CollaborationErrorNotice language={identity.language} error={data.error} onRetry={()=>setRetry(x=>x+1)}/>:
    !data?.value?<p role="status">{t.loading}</p>:!data.value.available?<p>{t.noBody}</p>:<>
      <pre>{data.value.text}</pre>
      {offset>0 && <Button onClick={()=>setOffset(n=>Math.max(0,n-8192))}>{t.older}</Button>}
      {data.value.nextOffset!==null && <Button onClick={()=>setOffset(data.value!.nextOffset!)}>{t.more}</Button>}
    </>)}</details>;
}
function RequestRow({identity,id,title,t,revision}:{identity:Identity;id:string;title:string;t:Labels;revision:string}){
  const [open,setOpen]=useState(false);
  const [offset,setOffset]=useState(0);
  const [retry,setRetry]=useState(0);
  const data=useRead<RequestDetail>(open?{...identity.target,action:'attempt.request.read',providerRequestId:id,messageOffset:offset}:null,identity,revision+retry);
  const detail=data?.value;
  const tr=projectText(identity.language);
  return <details onToggle={e=>{if(e.target===e.currentTarget)setOpen(e.currentTarget.open);}}><DisclosureSummary>{title}</DisclosureSummary>{open && (
    data?.error?<CollaborationErrorNotice language={identity.language} error={data.error} onRetry={()=>setRetry(x=>x+1)}/>:
    !detail?<p role="status">{t.loading}</p>:<>
      {detail.request.errorMessage && <CollaborationErrorNotice language={identity.language} error={[detail.request.errorCode,detail.request.errorMessage].filter(Boolean).join(' · ')} summary={failureSummary(detail.request.errorMessage,identity.language)}/>}
      <details><DisclosureSummary>{tr('problem.technical')}</DisclosureSummary>
        <dl className="project-fields"><dt>{t.id}</dt><dd><code>{id}</code></dd>
          {detail.request.profileId && <><dt>{t.profile}</dt><dd>{detail.request.profileId}</dd></>}
          {detail.request.apiSurface && <><dt>{tr('problem.api')}</dt><dd>{detail.request.apiSurface}</dd></>}
          {detail.partitions.length>0 && <><dt>{t.source}</dt><dd>{detail.partitions.map(p=>p.kind+' ('+p.count+')').join(' · ')}</dd></>}
          {detail.request.toolCallIds.length>0 && <><dt>{t.tools}</dt><dd>{detail.request.toolCallIds.join(', ')}</dd></>}
        </dl>
      </details>
      {detail.request.inputCount!=null && <h4>{t.input} ({detail.request.inputCount})</h4>}
      {detail.messages.map(m=><article key={m.index}><div><strong>{tr('problem.role.'+(['user','assistant','system','developer','tool'].includes(m.role) ? m.role : 'other'))}</strong></div>
        <details><DisclosureSummary>{tr('problem.technical')}</DisclosureSummary>
          <p>{[m.source,m.label].filter(Boolean).join(' · ')}</p>
          {m.blocks.map((block,n)=>block.callId || block.resultForCallId || block.providerCallId ? <code key={n}>{block.callId||block.resultForCallId||block.providerCallId} </code>:null)}
        </details>
        {m.filesystemReferences.map(ref=><div key={ref.itemId}>{ref.label}</div>)}
        <InputBody identity={identity} id={id} index={m.index} t={t}/></article>)}
      {offset>0 && <Button onClick={()=>setOffset(n=>Math.max(0,n-40))}>{t.older}</Button>}
      {detail.nextMessageOffset!==null && <Button onClick={()=>setOffset(detail.nextMessageOffset!)}>{t.more}</Button>}
    </>)}</details>;
}
export function MemberRequests(props:Props){
  const t=labels[props.language];
  const [open,setOpen]=useState(false);
  const [before,setBefore]=useState<number>();
  const [retry,setRetry]=useState(0);
  const refresh=useCallback(()=>setRetry(x=>x+1),[]);
  const revision=props.status+':'+retry;
  const data=useRead<RequestList>(open?{...props.target,action:'attempt.requests.list',beforeSequence:before}:null,props,revision);
  return <details className="project-member-requests" onToggle={e=>{if(e.target===e.currentTarget)setOpen(e.currentTarget.open);}}><DisclosureSummary>{t.requests}</DisclosureSummary>{open && (
    data?.error?<CollaborationErrorNotice language={props.language} error={data.error} onRetry={refresh}/>:!data?.value?<p role="status">{t.loading}</p>:<>
      <Button onClick={refresh}>{t.refresh}</Button>
      {data.value.requests.length===0 && <p>{t.empty}</p>}
      {data.value.requests.map(r=><RequestRow key={r.id} identity={props} id={r.id} t={t} revision={revision}
        title={[r.model || t.requests, statusLabel(t,r.outcome), '#'+r.sequence].filter(Boolean).join(' · ')}/>)}
      {before!==undefined && <Button onClick={()=>setBefore(undefined)}>{t.latest}</Button>}
      {data.value.nextBefore!==null && <Button onClick={()=>setBefore(data.value!.nextBefore!)}>{t.previous}</Button>}
    </>)}</details>;
}
