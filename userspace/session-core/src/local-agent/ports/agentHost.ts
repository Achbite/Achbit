import { LocalAgentHttpPort } from './transport.js';
import {
  type AgentHostPort, type JsonObject, type AgentSettings, decodeAgentSettings, type AgentModel,
  isLlmReasoningEffort, decodeAgentModelParameters, type SessionCreationInput, type AgentContext,
  type SessionProjection,
} from '@achbit/protocol';
import { isExactRecord, isNonEmptyText } from './validation.js';


export class HttpAgentHostPort extends LocalAgentHttpPort implements AgentHostPort {
  collaboration(action: string, args: JsonObject, signal?: AbortSignal): Promise<JsonObject> {
    return this.json('/api/local-agent/collaboration', { method: 'POST', body: JSON.stringify({ action, ...args }), signal });
  }

  async settings(): Promise<AgentSettings> {
    return decodeAgentSettings(await this.json('/api/local-agent/agents/settings'));
  }

  async models(): Promise<readonly AgentModel[]> {
    const value: unknown = await this.json('/api/local-agent/agents/models');
    if (!Array.isArray(value)) throw new Error('agent_models_invalid');
    return value.map(model => {
      if (!isExactRecord(model, ['profileId', 'name', 'model', 'reasoningEfforts', 'parameters'], ['reasoningEffort', 'thinking'])
        || ![model.profileId, model.name, model.model].every(isNonEmptyText)
        || !Array.isArray(model.reasoningEfforts) || !model.reasoningEfforts.every(isLlmReasoningEffort)
        || model.reasoningEffort !== undefined && !isLlmReasoningEffort(model.reasoningEffort)
        || model.thinking !== undefined && model.thinking !== 'enabled' && model.thinking !== 'disabled') {
        throw new Error('agent_models_invalid');
      }
      return { profileId: model.profileId as string, name: model.name as string, model: model.model as string,
        parameters: decodeAgentModelParameters(model.parameters),
        reasoningEfforts: [...model.reasoningEfforts],
        ...(model.reasoningEffort !== undefined ? { reasoningEffort: model.reasoningEffort } : {}),
        ...(model.thinking !== undefined ? { thinking: model.thinking } : {}) };
    });
  }

  async createSession(input: SessionCreationInput & { profileId: string; agentContext: AgentContext }): Promise<SessionProjection> {
    const value = await this.json<SessionProjection>('/api/local-agent/agents/sessions', { method: 'POST', body: JSON.stringify(input) });
    if (value.sessionId !== input.sessionId || value.agentContext?.parentCallId !== input.agentContext.parentCallId) throw new Error('agent_session_identity_mismatch');
    return value;
  }
}
