import type {
  AgentOperation, SessionOperation, TodoItem, ModelInteractionRequest, ExecutionPlanStep,
  PlanOperation,
} from '@achbit/protocol';


export type SessionControlCall =
  | { kind: 'agent'; callId: string; operation: AgentOperation }
  | { kind: 'session'; callId: string; operation: SessionOperation }
  | { kind: 'artifactPresent'; callId: string; items: ArtifactPresentationInput[] }
  | { kind: 'pluginActivate'; callId: string; pluginUris: string[] }
  | {
      kind: 'todoUpdate';
      callId: string;
      items: TodoItem[];
    }
  | {
      kind: 'interaction';
      callId: string;
      request: ModelInteractionRequest;
    }
  | {
      kind: 'plan';
      callId: string;
      draft: PlanPublicationDraft | PlanScopeExtension;
    };

export interface ArtifactPresentationInput { artifactId: string; label: string; deliveryId?: string }

export interface PlanPublicationDraft {
  title: string;
  summary: string;
  steps: ExecutionPlanStep[];
  mutationManifest: PlanOperation[];
}

export interface PlanScopeExtension {
  mode: 'extendScope';
  summary: string;
  mutationManifest: PlanOperation[];
}
