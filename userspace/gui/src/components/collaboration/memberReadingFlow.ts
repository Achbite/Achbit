import type { CollaborationAttempt, CollaborationAttemptActivity, CollaborationAttemptCommunication, CollaborationTask, SessionProjection } from '@achbit/protocol';
import { resolveAttemptDelivery } from './memberDelivery';
import { projectionItems, type ProjectionItem } from '../local-agent/conversationItems';
import { conversationDisplay } from '../local-agent/conversationDisplay';

interface RowBase { key: string; at?: string }
export type ReadingRow = RowBase & (
  | { kind: 'assignment'; task: CollaborationTask }
  | { kind: 'loopInput'; task: CollaborationTask; attempt: CollaborationAttempt; trigger: 'mail'|'retry'|'revision'|'next'; vendorTurn?:number }
  | { kind: 'attempt'; task: CollaborationTask; attempt: CollaborationAttempt; index: number; vendorTurn?:number; delivery: ReturnType<typeof resolveAttemptDelivery> }
  | { kind: 'reply'; task: CollaborationTask; attempt: CollaborationAttempt; fact: CollaborationAttemptActivity }
  | { kind: 'tool'; task: CollaborationTask; attempt: CollaborationAttempt; fact: CollaborationAttemptActivity }
  | ({kind:'mail'} | {kind:'loopMail'}) & { task: CollaborationTask; attempt: CollaborationAttempt; mail: CollaborationAttemptCommunication }
  | { kind: 'sessionTool'; task:CollaborationTask; attempt:CollaborationAttempt; projection: SessionProjection; item:Extract<ProjectionItem,{type:'toolGroup'}> }
  | { kind: 'session'; item: Exclude<ProjectionItem,{type:'reasoning'}> }
);

export function readingClock(value?: string): number | undefined {
  if (!value) return;
  const stamp = /^\d{13}$/.test(value) ? Number(value) : Date.parse(value);
  if (Number.isFinite(stamp)) return stamp;
}

/** Each source owns its order. Undated items stay beside their neighbours without gaining a display time. */
function mergeSources(sources: ReadingRow[][]): ReadingRow[] {
  const merged: {row: ReadingRow; order: number}[] = [];
  let previousSource = -Infinity;
  for (const source of sources) {
    const first = source.map(row => readingClock(row.at)).find(value => value !== undefined);
    let order = first ?? previousSource;
    for (const row of source) {
      order = Math.max(order, readingClock(row.at) ?? order);
      merged.push({row, order});
    }
    previousSource = order;
  }
  return merged.sort((a,b) => a.order - b.order).map(entry => entry.row);
}

export function sourceSpeaker(fact:CollaborationAttemptActivity, attempt:CollaborationAttempt): 'assistant'|'human'|undefined {
  if (fact.kind!=='message' || !fact.text) return;
  if (fact.role==='user') return attempt.registration.kind==='native' && fact.source==='achbit.userInput' ? 'human' : undefined;
  if (fact.role==='assistant' || attempt.registration.kind==='native' && !fact.role) return 'assistant';
}

export function sourcedReplies(events: readonly CollaborationAttemptActivity[], attempt: CollaborationAttempt) {
  const replies = new Map<string, CollaborationAttemptActivity>();
  for (const fact of events) {
    if (!sourceSpeaker(fact,attempt)) continue;
    if (attempt.result && fact.itemId && fact.itemId===attempt.deliveryItemId) {
      if (attempt.status==='succeeded') continue;
      // Only the exact final diagnostic belongs to the failure row. Keep partial or distinct replies.
      if (attempt.status==='failed' && fact.role==='assistant' && fact.phase==='final' && fact.text===attempt.result) continue;
    }
    const key = fact.itemId ?? String(fact.sequence);
    const previous = replies.get(key);
    if (!previous || fact.sequence >= previous.sequence) replies.set(key, fact);
  }
  return [...replies.values()].sort((left,right) => left.sequence - right.sequence);
}

interface AttemptFacts {
  attempt: CollaborationAttempt;
  activity?: CollaborationAttemptActivity[];
  communications?: CollaborationAttemptCommunication[];
  hostActivity?: CollaborationAttemptActivity[];
  nextBeforeActivitySequence?: number | null;
}

function toolRows(events: CollaborationAttemptActivity[], task: CollaborationTask, attempt: CollaborationAttempt,
  seen: Set<string>, source: 'activity'|'host'): Extract<ReadingRow, {kind:'tool'}>[] {
  const tools = new Map<string, CollaborationAttemptActivity>();
  // Overlapping pages can replay an earlier state after its completion.
  for (const fact of [...events].sort((a,b)=>a.sequence-b.sequence)) {
    if (fact.kind !== 'tool') continue;
    const id = fact.itemId ?? JSON.stringify([source,fact.sequence]);
    if (fact.itemId && seen.has(fact.itemId)) continue;
    const first = tools.get(id);
    tools.set(id, first ? {...first, ...fact, sequence:first.sequence, createdAt:first.createdAt ?? fact.createdAt,
      label:fact.label ?? first.label, inputPreview:fact.inputPreview ?? first.inputPreview,
      commandPreview:fact.commandPreview ?? first.commandPreview} : fact);
  }
  return [...tools].map(([id, fact]) => {
    if (fact.itemId) seen.add(fact.itemId);
    return {kind:'tool', key:JSON.stringify([attempt.id,'tool',id]), at:fact.createdAt, task, attempt, fact};
  });
}

function attemptRows(task: CollaborationTask, detail: AttemptFacts, sessionItemIds: Set<string>, session?: SessionProjection | null): ReadingRow[] {
  const {attempt, activity = [], communications = [], hostActivity = []} = detail;
  const sameSession = !!session && session.sessionId === attempt.sessionId;
  const shownTools = new Set<string>();
  if (sameSession && attempt.runId) {
    for (const item of session.activities) {
      if (item.runId === attempt.runId && item.callId) shownTools.add(item.callId);
    }
  }
  const speech = sourcedReplies(activity, attempt).filter(fact => !(sameSession && fact.itemId && sessionItemIds.has(fact.itemId)))
    .map((fact): Extract<ReadingRow,{kind:'reply'}> => ({kind:'reply', fact, task, attempt, at:fact.createdAt,
      key:JSON.stringify([attempt.id, 'reply', fact.itemId ?? fact.sequence])}));
  const turns = new Map(activity.filter(fact=>fact.phase==='turnStart' && fact.vendorTurn && fact.vendorTurn>1)
    .map(fact=>[fact.vendorTurn!,fact]));
  const items = [...speech, ...toolRows(activity, task, attempt, shownTools,'activity'),
    ...[...turns].map(([vendorTurn,fact])=>({kind:'loopInput' as const, key:JSON.stringify(['vendor-input',attempt.id,vendorTurn]),
      task,attempt,trigger:'next' as const,vendorTurn,at:fact.createdAt,fact}))].sort((a,b) => a.fact.sequence-b.fact.sequence);
  // Host-only evidence and mailbox deliveries have independent sequence numbers.
  const evidence = toolRows(hostActivity, task, attempt, shownTools,'host');
  const letters = new Map(communications.map(mail => [mail.direction + ':' + mail.messageId, mail]));
  const messages = [...letters.values()].map((mail): Extract<ReadingRow,{kind:'mail'|'loopMail'}> => {
    const trigger = mail.direction==='received' && !!mail.receivedAt && (mail.readerInput || !!attempt.replyTo && mail.replyTo===attempt.replyTo);
    return {kind:trigger?'loopMail':'mail', mail, task, attempt, key:JSON.stringify([attempt.id,'mail',mail.direction,mail.messageId]),
      at:mail.direction === 'sent' ? mail.createdAt : mail.receivedAt};
  });
  messages.sort((a,b) => {
    const left = readingClock(a.at), right = readingClock(b.at);
    if (left !== undefined && right !== undefined && left !== right) return left-right;
    return a.mail.sequence-b.mail.sequence;
  });
  return mergeSources([items, evidence, messages]);
}

export function memberFlow(tasks: CollaborationTask[], session?: SessionProjection | null,
  facts?: ReadonlyMap<string, AttemptFacts>): ReadingRow[] {
  const sources: ReadingRow[][] = [];
  const assignedRuns = new Map<string,{task:CollaborationTask;attempt:CollaborationAttempt}>();
  const assignmentCommands = new Set<string>();
  const delivered = new Map<string,string>();
  const sessionItemIds = new Set(session ? [...session.narratives.map(item => item.narrativeId),
    ...session.messages.filter(item=>item.role==='user' && item.commandId).map(item=>item.messageId)] : []);
  for (const task of tasks) {
    const group: ReadingRow[] = [{kind:'assignment',key:'task:'+task.id,at:task.attempts[0]?.startedAt ?? task.createdAt,task}];
    task.attempts.forEach((attempt,index) => {
      const detail = facts?.get(attempt.id);
      assignmentCommands.add(attempt.id);
      if (session && attempt.sessionId === session.sessionId) {
        if (attempt.runId) {
          assignedRuns.set(attempt.runId,{task,attempt});
          if (attempt.status==='succeeded' && attempt.result) delivered.set(attempt.runId,attempt.result);
        }
      }
      // The attempt read does not contain the scoped task history's receipt annotations.
      const current = {...attempt,...detail?.attempt};
      if (index>0 && attempt.startedAt) {
        const trigger = attempt.readerDispatch ?? (previousWaiting(task,index) && attempt.replyTo ? 'mail' : undefined);
        if (trigger) group.push({kind:'loopInput',key:'attempt-input:'+attempt.id,at:attempt.startedAt,task,attempt,trigger});
      }
      const delivery = resolveAttemptDelivery(current, detail?.activity ?? [], detail?.nextBeforeActivitySequence === null);
      const primary = current.status==='succeeded' && current.historySource?.kind==='official' && current.historySource.driver==='dsh'
        ? detail?.activity?.find(fact=>fact.vendorTurn===1 && fact.phase==='final' && fact.itemId && fact.text) : undefined;
      const outcome: Extract<ReadingRow,{kind:'attempt'}> = {
        kind:'attempt',key:'attempt:'+attempt.id,at:attempt.completedAt ?? attempt.startedAt,task,attempt,index,
        delivery:primary ? {itemId:primary.itemId,text:primary.text!} : delivery};
      let positioned = false;
      if (detail) {
        const identified = {...detail,attempt:primary ? {...current,deliveryItemId:undefined} :
          delivery?.itemId && !current.deliveryItemId ? {...current,deliveryItemId:delivery.itemId} : current};
        for (const row of attemptRows(task, identified, sessionItemIds, session)) {
          if (primary && row.kind==='reply' && row.fact.itemId===primary.itemId && row.fact.vendorTurn===1) {
            positioned=true;
            group.push({...outcome,at:row.at,vendorTurn:1});
          } else group.push(row);
        }
      }
      if (!positioned) group.push(outcome);
    });
    sources.push(group);
  }
  if (session) {
    const assignmentInputs = new Set((session.tokenUsageHistory ?? []).filter(run => assignedRuns.has(run.runId)).map(run => run.inputMessageId));
    const group: ReadingRow[] = [];
    for (const item of projectionItems(session)) {
      if (item.type === 'reasoning') continue;
      if (item.type === 'message') {
        const message = item.value;
        if (message.role === 'user') {
          if (!message.commandId || message.assignmentTaskId || assignmentCommands.has(message.commandId) || assignmentInputs.has(message.messageId)) continue;
        } else if (message.role !== 'assistant' || delivered.get(message.runId)===message.content) continue;
      }
      if (item.type === 'toolGroup' && item.values.length && !item.batchConflicts?.length
        && item.values.every(activity => activity.kind === 'tool' && !activity.agent)) {
        // The Session has already grouped these calls; expose their actual times before mixing in mail.
        for (const activity of item.values) {
          const identity=assignedRuns.get(activity.runId);
          const common={key:'session:tool:'+activity.activityId,at:activity.startedAt,item:{...item,values:[activity]}};
          group.push(identity ? {kind:'sessionTool', ...common, ...identity, projection:session}
            : {kind:'session',...common});
        }
      } else {
        const at = item.type === 'toolGroup' ? item.values[0]?.startedAt : item.value.createdAt;
        group.push({kind:'session',key:'session:'+item.type+':'+item.sequence,at,item});
      }
    }
    sources.push(group);
  }
  return mergeSources(sources);
}

function previousWaiting(task: CollaborationTask, index: number) {
  return task.attempts[index-1]?.status==='waiting';
}

/** Keep a stable window of primary records while their source activity arrives. */
export function visibleFlow(rows: ReadingRow[], count: number, focusId?: string, replyCount=count) {
  const grouped = groupMemberTools(rows);
  const primary = grouped.filter(row => row.kind==='assignment' || row.kind==='attempt' || row.kind==='session');
  const start = Math.max(0, primary.length - count);
  const selected = new Set(primary.slice(start).map(row => row.key));
  const taskIds = new Set<string>();
  const attemptIds = new Set<string>();
  for (const row of primary) {
    if (row.kind !== 'attempt' || !(selected.has(row.key) || row.attempt.id === focusId)) continue;
    selected.add(row.key);
    taskIds.add(row.task.id);
    attemptIds.add(row.attempt.id);
  }
  const replies = grouped.filter(row => row.kind === 'tools' ? attemptIds.has(row.items[0].attempt.id)
    : row.kind==='reply' && attemptIds.has(row.attempt.id));
  const recent = replies.slice(Math.max(0, replies.length - replyCount));
  // A directly addressed attempt must not look tool-free merely because newer
  // attempts consumed the window. Reserve one slot without growing the budget.
  const focusedProcess = (row: GroupedRow) => row.kind === 'tools' && row.items[0].attempt.id === focusId
    && row.items.some(item => item.kind === 'tool' || item.kind === 'sessionTool');
  if (focusId && recent.length && !recent.some(focusedProcess)) {
    const addressed = replies.findLast(focusedProcess);
    if (addressed) recent.splice(0, 1, addressed);
  }
  for (const row of recent) selected.add(row.key);
  return {earlier:start + replies.length - recent.length, rows:grouped.filter(row => selected.has(row.key)
    || row.kind==='assignment' && taskIds.has(row.task.id)
    || (row.kind==='loopInput' || row.kind==='loopMail') && attemptIds.has(row.attempt.id))};
}


type MailRow = Extract<ReadingRow,{kind:'mail'|'loopMail'}>;
export type MemberMailRow = MailRow;
type ProcessRow = Extract<ReadingRow, {kind:'tool'|'mail'|'sessionTool'}>;
export type MemberToolGroupRow = {kind:'tools'; key:string; items:ProcessRow[]};
type GroupedRow = Exclude<ReadingRow, ProcessRow> | MemberToolGroupRow;

/** Fold observed, closed execution segments; an active run or failure remains readable. */
export function memberProcessFor(rows: GroupedRow[], details: ReadonlyMap<string, AttemptFacts>, session: SessionProjection | null) {
  const attemptsByRun = new Map<string,CollaborationAttempt>();
  const delivered = new Map<string,{id:string; elapsedMs?:number}>();
  for (const row of rows) {
    if (row.kind !== 'assignment') continue;
    // Keep the legacy untyped wait with its delivery; a mailbox checkpoint is a separate segment.
    let final: {id:string; elapsedMs?:number} | undefined;
    let end: number | undefined;
    for (const attempt of [...row.task.attempts].reverse()) {
      const current = details.get(attempt.id)?.attempt ?? attempt;
      if (current.status === 'waiting' && current.replyTo) {
        // The job is waiting, but this execution segment has reached its checkpoint.
        // Give it its own disclosure without borrowing the resumed attempt's ID or duration.
        const start = readingClock(attempt.startedAt ?? current.startedAt);
        const paused = readingClock(attempt.completedAt ?? current.completedAt);
        delivered.set(current.id, {id:current.id, elapsedMs:start !== undefined && paused !== undefined && paused >= start ? paused-start : undefined});
        final=undefined;
      } else if (current.status !== 'waiting') {
        final = current.status === 'succeeded' && current.result ? {id:current.id} : undefined;
        end = readingClock(attempt.completedAt ?? current.completedAt);
      }
      if (final) {
        const start = readingClock(attempt.startedAt ?? current.startedAt);
        final.elapsedMs = start !== undefined && end !== undefined && end >= start ? end-start : undefined;
        delivered.set(current.id, final);
      }
      if (current.runId && current.sessionId === session?.sessionId) attemptsByRun.set(current.runId, current);
    }
  }
  const settled = conversationDisplay(session).displaySettledRunIds;
  const vendorSettled = new Set<string>();
  const vendorKey=(attempt:string,turn:number)=>JSON.stringify([attempt,turn]);
  // Settlement belongs to the loaded evidence, not to whichever reply slice
  // happened to fit in the current viewport budget.
  for (const [attemptId, detail] of details) {
    for (const fact of detail.activity ?? []) {
      if (fact.phase === 'final' && fact.vendorTurn) vendorSettled.add(vendorKey(attemptId, fact.vendorTurn));
    }
  }
  for (const row of rows) {
    if (row.kind==='attempt' && row.vendorTurn) vendorSettled.add(vendorKey(row.attempt.id,row.vendorTurn));
    if (row.kind==='reply' && row.fact.phase==='final' && row.fact.vendorTurn) vendorSettled.add(vendorKey(row.attempt.id,row.fact.vendorTurn));
  }
  return (row: GroupedRow) => {
    if (row.kind==='reply' && row.fact.phase==='final') return;
    const firstTool = row.kind==='tools' ? row.items.find(item=>item.kind==='tool') : undefined;
    const fact = row.kind==='reply' ? row.fact : firstTool?.kind==='tool' ? firstTool.fact : undefined;
    const id = row.kind==='reply' ? row.attempt.id : firstTool?.attempt.id;
    if (id && fact?.vendorTurn) {
      const key=vendorKey(id,fact.vendorTurn);
      if (vendorSettled.has(key)) return {id:key};
      const attempt = row.kind==='reply' ? row.attempt : firstTool?.attempt;
      if (fact.vendorTurn===1 && attempt?.status==='waiting' && attempt.replyTo) return delivered.get(attempt.id);
      return;
    }
    let attempt: CollaborationAttempt | undefined;
    if (row.kind === 'tools') attempt = row.items[0].attempt;
    else if (row.kind === 'reply' && sourceSpeaker(row.fact,row.attempt) === 'assistant') attempt = row.attempt;
    else if (row.kind === 'session') {
      const item = row.item;
      if (item.type === 'message' || (item.type === 'interaction' && item.value.status === 'pending')
        || (item.type === 'plan' && item.value.planId === session?.pendingPlan?.planId && item.value.revision === session.pendingPlan.revision)) return;
      const run = item.type === 'toolGroup' ? item.values[0]?.runId : item.value.runId;
      if (!run) return;
      attempt = attemptsByRun.get(run);
      if (!attempt && settled.has(run)) return {id: run, elapsedMs: session?.runTimings?.find(t => t.runId === run)?.responseElapsedMs};
    }
    if (!attempt) return;
    return delivered.get(attempt.id);
  };
}

/** Process facts share one disclosure until a statement, delivery or different attempt starts. */
export function groupMemberTools(ordered: readonly ReadingRow[]): GroupedRow[] {
  const grouped: GroupedRow[] = [];
  let previous: ReadingRow | undefined;
  for (const row of ordered) {
    const last = grouped.at(-1);
    if (row.kind === 'tool' || row.kind === 'mail' || row.kind === 'sessionTool') {
      if (last?.kind === 'tools' && last.items[0].task.id === row.task.id && last.items[0].attempt.id === row.attempt.id) {
        last.items.push(row);
      } else {
        grouped.push({kind:'tools',key:JSON.stringify(['tools',row.task.id,row.attempt.id,previous?.key]),items:[row]});
      }
    } else if (row.kind === 'session' && row.item.type === 'toolGroup' && last?.kind === 'session'
      && last.item.type === 'toolGroup' && last.item.groupId === row.item.groupId
      && last.item.values[0]?.runId === row.item.values[0]?.runId && previous?.kind === 'session') {
      last.item.values.push(...row.item.values);
    } else if (row.kind === 'session' && row.item.type === 'toolGroup') {
      grouped.push({...row,item:{...row.item,values:[...row.item.values]}});
    } else {
      grouped.push(row);
    }
    previous = row;
  }
  return grouped;
}


/** A native attempt owns its workspace. A vendor history ID never identifies an Achbit workspace. */
export function memberReadingScopes(rows: GroupedRow[], scopeSessionId: string, nativeMemberSessionId?: string) {
  const groups: {key:string;sessionId:string;absoluteOnly:boolean;rows:GroupedRow[]}[] = [];
  let previous: GroupedRow | undefined;
  for (const row of rows) {
    const attempt = row.kind === 'tools' ? row.items[0].attempt : row.kind === 'assignment' ? row.task.attempts[0]
      : row.kind === 'session' ? undefined : row.attempt;
    const nativeSession = row.kind === 'session' ? scopeSessionId : attempt?.registration.kind === 'native'
      ? attempt.sessionId ?? nativeMemberSessionId : !attempt ? nativeMemberSessionId : undefined;
    const sessionId = nativeSession ?? scopeSessionId;
    const absoluteOnly = !nativeSession;
    const last = groups.at(-1);
    if (last && last.sessionId === sessionId && last.absoluteOnly === absoluteOnly) last.rows.push(row);
    else groups.push({key:JSON.stringify([sessionId,absoluteOnly,previous?.key]),sessionId,absoluteOnly,rows:[row]});
    previous = row;
  }
  return groups;
}
