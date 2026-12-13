export const LOCAL_AGENT_PROTOCOL_VERSION = 'achbit.local-agent' as const;
export const CONVERSATION_COMMAND_VERSION = 'achbit.command.v3' as const;
export const COMMAND_REPLY_VERSION = 'achbit.command-reply.v3' as const;
export const SESSION_EVENT_VERSION = 'achbit.session-event.v5' as const;
export const SESSION_PROJECTION_VERSION = 'achbit.session-projection.v6' as const;
export const PROVIDER_EVENT_VERSION = 'achbit.provider-event' as const;
export const KERNEL_REQUEST_VERSION = 'achbit.kernel-request' as const;
export const KERNEL_REPLY_VERSION = 'achbit.kernel-reply' as const;
export const SESSION_CONTROL_INTERACTION_REQUEST = 'interaction.request' as const;
export const SESSION_CONTROL_PLAN_PUBLISH = 'plan.publish' as const;
export const SESSION_CONTROL_TODO_UPDATE = 'todo.update' as const;
export const SESSION_CONTROL_PLUGIN_ACTIVATE = 'plugin.activate' as const;
export const SESSION_CONTROL_ARTIFACT_PRESENT = 'artifact.present' as const;
export const SESSION_CONTROL_AGENT = 'agent' as const;
export const SESSION_CONTROL_SESSION = 'session' as const;

export type JsonObject = Record<string, unknown>;
