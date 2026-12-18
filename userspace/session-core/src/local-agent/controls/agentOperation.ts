import { SessionControlError, requiredIdentifier, isRecord, assertExactKeys, requiredText } from './validation.js';
import {
  type JsonObject, type AgentOperation, isProjectDeliveryMode, isLlmReasoningEffort, decodeAgentContribution,
  validatePermissionPatches, decodeAgentRecipe, teamKey, decodeAgentHelpers, type AgentCapabilities,
} from '@achbit/protocol';


function deliveryOptions(input: Record<string, unknown>) {
  const { deliveryMode } = input;
  if (deliveryMode === undefined) return {};
  const direct = input.action === 'projectAssign' ? input.deliverTo !== undefined
    : (input.type === undefined || input.type === 'message') && input.replyTo === undefined && !input.broadcast && !input.subscribers;
  if (!direct || !isProjectDeliveryMode(deliveryMode))
    throw new SessionControlError('project_delivery_mode_invalid', 'Choose notify, text or work for a direct message.', '$.deliveryMode');
  return { deliveryMode };
}

function selectedReferenceIds(input: Record<string, unknown>): { referenceIds?: string[] } {
  if (input.referenceIds === undefined) return {};
  if (!Array.isArray(input.referenceIds) || input.referenceIds.length > 8 || new Set(input.referenceIds).size !== input.referenceIds.length) {
    throw new SessionControlError('agent_reference_ids_invalid', 'Select up to eight distinct attachment referenceIds.', '$.referenceIds');
  }
  return { referenceIds: input.referenceIds.map(id => requiredIdentifier(id, 'referenceIds')) };
}

function decodeProjectExecutor(value: JsonObject[string]): NonNullable<Extract<AgentOperation,{action:'projectCreateMember'}>['executor']> {
  if (!isRecord(value)) throw new SessionControlError('project_executor_invalid','Supply the private CLI definition.');
  if (value.transport==='native-protocol') {
    assertExactKeys(value,['name','kind','executable','transport','model','effort'],['model','effort']);
    if ((value.kind!=='pi' && value.kind!=='codex' && value.kind!=='dsh') || value.executable!==value.kind)
      throw new SessionControlError('project_executor_invalid','Choose pi, codex or dsh by its installed name, or use a registration for another path.');
    return {kind:value.kind,executable:value.kind,name:requiredText(value.name,'name'),transport:value.transport as 'native-protocol',
      ...(value.model!==undefined && {model:requiredText(value.model,'model')}),...(value.effort!==undefined && {effort:requiredText(value.effort,'effort')})};
  }
  const optional=['args','model','effort','timeoutMs'];
  assertExactKeys(value,['name','kind','executable','transport',...optional],optional);
  if (value.kind!=='custom' || value.transport!=='oneshot-stdio') throw new SessionControlError('project_executor_invalid','Use the custom oneshot-stdio transport.');
  const executor:Extract<AgentOperation,{action:'projectCreateMember';executor:unknown}>['executor']={
    name:requiredText(value.name,'name'), kind:value.kind, executable:requiredText(value.executable,'executable'), transport:value.transport,
  };
  if(value.args!==undefined) {
    if(!Array.isArray(value.args) || !value.args.every((arg):arg is string=>typeof arg==='string')) throw new SessionControlError('project_executor_invalid','CLI args must be strings.');
    executor.args=value.args;
  }
  if(value.timeoutMs!==undefined) {
    if(typeof value.timeoutMs!=='number' || !Number.isSafeInteger(value.timeoutMs) || value.timeoutMs<1)
      throw new SessionControlError('project_executor_invalid','Specify a positive timeoutMs.');
    executor.timeoutMs=value.timeoutMs;
  }
  if(value.model!==undefined) executor.model=requiredText(value.model,'model');
  if(value.effort!==undefined) executor.effort=requiredText(value.effort,'effort');
  return executor;
}

function capacityReason(input: JsonObject): {requestCapacity?: string} {
  if (input.requestCapacity === undefined) return {};
  const reason = requiredText(input.requestCapacity, 'requestCapacity');
  if (reason.length > 1024) throw new SessionControlError('agent_capacity_reason_invalid', 'Capacity reason exceeds 1024 characters.', '$.requestCapacity');
  return {requestCapacity: reason};
}

export function decodeAgentOperation(input: JsonObject): AgentOperation {
  switch (input.action) {
    case 'models':
      assertExactKeys(input, ['action']);
      return { action: 'models' };
    case 'projectPublish':
      assertExactKeys(input,['action','kind'],['kind']);
      if (input.kind === undefined) return {action:'projectPublish'};
      if (input.kind !== 'progress' && input.kind !== 'acceptance') throw new SessionControlError('project_publication_invalid','Choose progress or acceptance.');
      return {action:'projectPublish',kind:input.kind};
    case 'projectMembers':
      assertExactKeys(input, ['action']);
      return { action: input.action };
    case 'projectConnectMembers':
      assertExactKeys(input, ['action','member','peer']);
      return {action:input.action, member:requiredText(input.member,'member'), peer:requiredText(input.peer,'peer')};
    case 'projectCreateMember':
    case 'projectAssign': {
      const optional=['model','effort'];
      const selected={
        ...(input.model===undefined ? {} : {model:requiredText(input.model,'model')}),
        ...(input.effort===undefined ? {} : {effort:requiredText(input.effort,'effort')}),
      };
      if (input.action==='projectCreateMember') {
        const lists=['contacts','subscriptions','sendTypes','receiveTypes'] as const;
        const flags=['canDelegate','canBroadcast'] as const;
        const config=[...optional,'firstWork','roleDescription',...flags,...lists];
        const privateCli=input.executor!==undefined;
        assertExactKeys(input,['action','name',privateCli?'executor':'registrationId',...config],config);
        const member:Extract<AgentOperation,{action:'projectCreateMember'}>={
          action:input.action, name:requiredText(input.name,'name'), ...selected,
          ...(privateCli ? {executor:decodeProjectExecutor(input.executor!)} : {registrationId:requiredIdentifier(input.registrationId,'registrationId')}),
        };
        if (input.firstWork !== undefined) {
          if (input.firstWork !== 'assignment' && input.firstWork !== 'inbox') throw new SessionControlError('project_first_work_invalid','Choose assignment or inbox.');
          member.firstWork = input.firstWork;
        }
        if(input.roleDescription!==undefined) member.roleDescription=requiredText(input.roleDescription,'roleDescription');
        for(const key of flags) {
          if(input[key]===undefined) continue;
          if(typeof input[key]!=='boolean') throw new SessionControlError('project_member_flag_invalid',key+' must be boolean.');
          member[key]=input[key];
        }
        for(const key of lists) {
          const list=input[key];
          if(list===undefined) continue;
          if(!Array.isArray(list) || list.length>512) throw new SessionControlError('project_member_routes_invalid',key+' must be a list of at most 512 entries.');
          member[key]=list.map(value=>requiredText(value,key));
        }
        return member;
      }
      const address=input.member===undefined?'memberId':'member';
      const assignmentFields=['requiredForAcceptance','deliverTo','deliveryMode','classicWorkerIds','consult','reviewerId','failureReviewerId','referenceIds',...optional];
      assertExactKeys(input,['action',address,'task',...assignmentFields],assignmentFields);
      if(input.deliverTo!==undefined && (input.classicWorkerIds!==undefined || input.reviewerId!==undefined))
        throw new SessionControlError('project_direct_route_invalid','Choose a direct delivery or an automatic workflow.');
      if (input.requiredForAcceptance !== undefined && typeof input.requiredForAcceptance !== 'boolean')
        throw new SessionControlError('project_acceptance_requirement_invalid','requiredForAcceptance must be boolean.');
      const workers=input.classicWorkerIds;
      if (workers !== undefined && (!Array.isArray(workers) || !workers.length || workers.length > 512 || workers.length !== new Set(workers).size))
        throw new SessionControlError('project_classic_workers_invalid','Select distinct classic team executors.');
      const consult=input.consult;
      if (consult!==undefined && (!Array.isArray(consult) || consult.length>8))
        throw new SessionControlError('project_consult_invalid','Supply up to eight contacts.');
      const contacts=Array.isArray(consult) ? consult.map(item=>{
        if (!item || typeof item!=='object' || Array.isArray(item)) throw new SessionControlError('project_consult_invalid','Specify the member and question.');
        assertExactKeys(item,['member','topic']);
        return {member:requiredText(item.member,'member'), topic:requiredText(item.topic,'topic')};
      }) : undefined;
      return {action:input.action,task:requiredText(input.task,'task'),
        ...deliveryOptions(input),
        ...(input.deliverTo!==undefined ? {deliverTo:requiredText(input.deliverTo,'deliverTo')} : {}),
        ...(Array.isArray(workers) ? {classicWorkerIds:workers.map(key=>requiredIdentifier(key,'classicWorkerIds'))} : {}),
        ...(input.requiredForAcceptance===undefined ? {} : {requiredForAcceptance:input.requiredForAcceptance}),...selected,...selectedReferenceIds(input),...(input.failureReviewerId === undefined ? {} : {failureReviewerId:requiredIdentifier(input.failureReviewerId,'failureReviewerId')}),...(input.reviewerId === undefined ? {} : {reviewerId:requiredIdentifier(input.reviewerId,'reviewerId')}),...(contacts ? {consult:contacts} : {}),
        ...(address==='member'?{member:requiredText(input.member,'member')}:{memberId:requiredIdentifier(input.memberId,'memberId')})};
    }
    case 'projectSend': {
      const optional = ['replyTo', 'type', 'tags', 'subscribers', 'broadcast', 'deliveryMode'];
      assertExactKeys(input, ['action', 'to', 'text', ...optional], optional);
      if (!Array.isArray(input.to) || input.to.length > 32 || !(input.to.length || input.subscribers === true || input.broadcast === true || (input.type === 'answer' && typeof input.replyTo === 'string'))) {
        throw new SessionControlError('agent_contacts_invalid', 'Choose authorized recipients, a subscription or a broadcast route.');
      }
      if (input.tags !== undefined && (!Array.isArray(input.tags) || input.tags.length > 32)) {
        throw new SessionControlError('agent_message_tags_invalid', 'Choose at most 32 message tags.');
      }
      for (const flag of ['subscribers', 'broadcast']) {
        if (input[flag] !== undefined && typeof input[flag] !== 'boolean') throw new SessionControlError('agent_message_route_invalid', flag + ' must be boolean.');
      }
      return { action: input.action, ...deliveryOptions(input), to: input.to.map(name => requiredText(name, 'to')), text: requiredText(input.text, 'text'),
        ...(input.replyTo === undefined ? {} : { replyTo: requiredIdentifier(input.replyTo, 'replyTo') }),
        ...(input.type === undefined ? {} : { type: requiredIdentifier(input.type, 'type', 128) }),
        ...(Array.isArray(input.tags) ? { tags: input.tags.map(tag => requiredIdentifier(tag, 'tags', 128)) } : {}),
        ...(typeof input.broadcast === 'boolean' ? { broadcast: input.broadcast } : {}),
        ...(typeof input.subscribers === 'boolean' ? { subscribers: input.subscribers } : {}) };
    }
    case 'projectInspect':
    case 'projectRetry':
      assertExactKeys(input, ['action', 'taskId', 'attemptId']);
      return { action: input.action, taskId: requiredIdentifier(input.taskId, 'taskId'), attemptId: requiredIdentifier(input.attemptId, 'attemptId') };
    case 'projectWait':
      assertExactKeys(input, ['action','replyTo']);
      return { action: input.action, replyTo: requiredIdentifier(input.replyTo,'replyTo') };
    case 'projectSetFailureReviewer': {
      if (input.reviewerId !== undefined) {
        assertExactKeys(input,['action','reviewerId']);
        return {action:input.action,reviewerId:requiredIdentifier(input.reviewerId,'reviewerId')};
      }
      assertExactKeys(input,['action','templateId','roleId']);
      return {action:input.action,templateId:requiredIdentifier(input.templateId,'templateId'),roleId:requiredIdentifier(input.roleId,'roleId')};
    }
    case 'projectConfigureModel': {
      assertExactKeys(input, ['action','member','model','effort'], ['model','effort']);
      if (input.model === undefined && input.effort === undefined)
        throw new SessionControlError('project_model_override_missing', 'Specify the model or reasoning effort.');
      if (input.effort !== undefined && input.effort !== 'inherit' && !isLlmReasoningEffort(input.effort))
        throw new SessionControlError('project_model_effort_invalid', 'Choose a supported reasoning effort or inherit.');
      return { action:input.action, member:requiredText(input.member,'member'),
        ...(input.model === undefined ? {} : {model:requiredText(input.model,'model')}),
        ...(input.effort === undefined ? {} : {effort:input.effort}) };
    }
    case 'projectRequestOpinion': {
      assertExactKeys(input, ['action','taskId','attemptId','reviewerId','proposal','question'], ['taskId','attemptId','proposal','question']);
      const common = { action: input.action, reviewerId: requiredIdentifier(input.reviewerId,'reviewerId'),
        ...(input.question != null ? { question: requiredText(input.question,'question') } : {}) } as const;
      if (input.taskId == null && input.attemptId == null) return { ...common, proposal: requiredText(input.proposal,'proposal') };
      return { ...common, taskId: requiredIdentifier(input.taskId,'taskId'), attemptId: requiredIdentifier(input.attemptId,'attemptId'),
        ...(input.proposal != null ? { proposal: requiredText(input.proposal,'proposal') } : {}) };
    }
    case 'projectReview':
      assertExactKeys(input, ['action', 'taskId', 'attemptId', 'decisionId', 'decision', 'note']);
      if (input.decision !== 'accept' && input.decision !== 'revise')
        throw new SessionControlError('project_review_decision_invalid', 'Choose accept or revise.', '$.decision');
      return { action: input.action, taskId: requiredIdentifier(input.taskId, 'taskId'), attemptId: requiredIdentifier(input.attemptId, 'attemptId'),
        decisionId: requiredIdentifier(input.decisionId, 'decisionId'), decision: input.decision, note: requiredText(input.note, 'note') };
    case 'spawn': {
      assertExactKeys(input, ['action', 'task', 'name', 'delivery', 'requestCapacity', 'referenceIds', 'profileId', 'reasoningEffort', 'preset', 'capabilities', 'loop', 'context', 'permissions', 'runner', 'permissionPolicy', 'workspaceSandbox', 'tools', 'productComponents', 'peerGroup', 'helpers', 'fileScope'],
        ['requestCapacity', 'referenceIds', 'profileId', 'reasoningEffort', 'preset', 'capabilities', 'loop', 'context', 'permissions', 'runner', 'permissionPolicy', 'workspaceSandbox', 'tools', 'productComponents', 'peerGroup', 'helpers', 'fileScope']);
      if (input.preset !== undefined && input.preset !== null) requiredText(input.preset, 'preset');
      if (input.capabilities !== undefined && ((!input.capabilities || typeof input.capabilities !== 'object' || Array.isArray(input.capabilities))
        || Object.entries(input.capabilities).some(([key, value]) => !['messaging', 'continuation', 'delegation'].includes(key)
          || typeof value !== 'boolean' && !(key === 'messaging' && value === 'parent')))) {
        throw new SessionControlError('agent_capabilities_invalid', 'continuation/delegation accept booleans; messaging accepts false, parent or true.');
      }
      if (input.delivery !== 'wait' && input.delivery !== 'async') {
        throw new SessionControlError('agent_delivery_invalid', 'delivery must be wait or async.', '$.delivery');
      }
      if (input.reasoningEffort !== undefined && !isLlmReasoningEffort(input.reasoningEffort)) {
        throw new SessionControlError('agent_reasoning_effort_invalid', 'Invalid reasoningEffort.');
      }
      let loop: Extract<AgentOperation, { action: 'spawn' }>['loop'];
      if (input.loop !== undefined) {
        if (!isRecord(input.loop) || Object.keys(input.loop).some(key => key !== 'controls' && key !== 'compaction')) {
          throw new SessionControlError('agent_loop_invalid', 'Use the returned Loop contribution choices.');
        }
        loop = Object.fromEntries(Object.entries(input.loop).map(([key, value]) => [key, decodeAgentContribution(value)]));
      }
      if (input.permissions !== undefined) validatePermissionPatches(input.permissions);
      const components = decodeAgentRecipe(Object.fromEntries(['runner', 'permissionPolicy', 'workspaceSandbox', 'tools', 'productComponents', 'fileScope']
        .filter(key => input[key] !== undefined).map(key => [key, input[key]])));
      return { action: input.action, task: requiredText(input.task, 'task'), name: requiredText(input.name, 'name'), delivery: input.delivery,
        ...components, ...capacityReason(input), ...selectedReferenceIds(input),
        ...(input.preset !== undefined ? { preset: input.preset as string | null } : {}),
        ...(input.peerGroup !== undefined ? {peerGroup:teamKey(input.peerGroup)} : {}),
        ...(input.helpers !== undefined ? {helpers:decodeAgentHelpers(input.helpers)} : {}),
        ...(input.capabilities !== undefined ? { capabilities: { ...input.capabilities } as Partial<AgentCapabilities> } : {}),
        ...(input.profileId !== undefined ? { profileId: requiredText(input.profileId, 'profileId') } : {}),
        ...(input.reasoningEffort !== undefined ? { reasoningEffort: input.reasoningEffort } : {}),
        ...(loop ? { loop } : {}),
        ...(input.context !== undefined ? { context: decodeAgentContribution(input.context) } : {}),
        ...(input.permissions !== undefined ? { permissions: structuredClone(input.permissions) } : {}) };
    }
    case 'send':
      assertExactKeys(input, ['action', 'agentId', 'text']);
      return { action: 'send', agentId: requiredIdentifier(input.agentId, 'agentId'), text: requiredText(input.text, 'text') };
    case 'compact':
      assertExactKeys(input, ['action', 'agentId', 'focus'], ['focus']);
      return { action: 'compact', agentId: requiredIdentifier(input.agentId, 'agentId'),
        ...(input.focus !== undefined ? { focus: requiredText(input.focus, 'focus') } : {}) };
    case 'assign':
      assertExactKeys(input, ['action', 'agentId', 'task', 'requestCapacity', 'referenceIds'], ['requestCapacity', 'referenceIds']);
      return { action: 'assign', agentId: requiredIdentifier(input.agentId, 'agentId'), task: requiredText(input.task, 'task'), ...capacityReason(input), ...selectedReferenceIds(input) };
    case 'wait': {
      assertExactKeys(input, ['action', 'taskIds'], ['taskIds']);
      if (input.taskIds === undefined) return { action: 'wait' };
      if (!Array.isArray(input.taskIds) || !input.taskIds.length) {
        throw new SessionControlError('agent_tasks_invalid', 'Provide a nonempty taskIds array or omit it to wait for the current tasks.');
      }
      const taskIds = input.taskIds.map(value => requiredIdentifier(value, 'taskIds'));
      if (new Set(taskIds).size !== taskIds.length) throw new SessionControlError('agent_tasks_invalid', 'Duplicate taskIds are not allowed.');
      return { action: 'wait', taskIds };
    }
    case 'cancel':
      assertExactKeys(input, ['action', 'taskId']);
      return { action: 'cancel', taskId: requiredIdentifier(input.taskId, 'taskId') };
    case 'close':
      assertExactKeys(input, ['action', 'agentId']);
      return { action: 'close', agentId: requiredIdentifier(input.agentId, 'agentId') };
    default: throw new SessionControlError('agent_action_invalid', 'Unsupported agent action. Use action=models to see available actions and parameters.', '$.action');
  }
}
