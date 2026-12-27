import type { PastedImageInput } from '../../services/pastedImage';
import type {
  UserSettings,
  ShellAuthorizationScope,
  FilesystemReference,
  GuidanceReference,
  AgentSettings,
  CommandReply,
  ConversationCatalog,
  ConversationSessionStatus,
  LlmProviderProfile,
  ModelConnection,
  LlmReasoningEffort,
  MessageFeedback,
  PluginCatalogProjection,
  PluginSelectionInput,
  PlanResponse,
  SessionProjection,
  HostWindowBinding,
} from '@achbit/protocol';
import type { ApprovalIdentity } from '../../components/local-agent/composerDecisions';
import type { ContextWindowReading } from '../contextWindowReading';
import type { ChildDeliveryIndex } from '../../components/local-agent/childDeliveryIndex';
import type { ReadingPosition } from '../readingPosition';
import type { PastedTextInput } from '../../services/pastedText';
import type { LocalInput } from '../localInputs';

export interface RetainedMessageResources {
  /** GUI error ownership; excluded from command construction. */
  submissionId?: string;
  /** A Continue button belongs to the terminal run that rendered it. Never sent on the wire. */
  afterRun?: { sessionId: string; runId: string };
  filesystemReferences?: FilesystemReference[];
  guidanceReferences?: GuidanceReference[];
}

export interface PendingFilesystemPath {
  path: string;
  kind: 'file' | 'directory';
}

export type StoreErrorSource =
  | 'initialization'
  | 'contextHistory'
  | 'projection'
  | 'catalog'
  | 'pluginCatalog'
  | 'profiles'
  | 'command'
  | 'operation'
  | { kind: 'input'; submissionId: string };

export type ReadStatus = { phase: 'loading' } | { phase: 'ready' } | { phase: 'error'; message: string };
export type PlanTarget = Pick<NonNullable<SessionProjection['pendingPlan']>, 'runId' | 'planId' | 'revision'> & { sessionId: string };

export interface LocalAgentState {
  welcomeIndex: number;
  sessionId: string | null;
  draftProjectId: string | null;
  independentDraftSessionId: string | null;
  /** Origin of a draft promoted by team setup before its first message. */
  preparedFromProjectId: string | null;
  draftCollaborationRole: 'standard' | 'planner';
  selectedProfileId: string | null;
  reasoningEffortOverride: LlmReasoningEffort | null;
  modelSettingsBusy: boolean;
  draftSubagentSettings: AgentSettings | null;
  subagentSettingsBusy: boolean;
  profiles: LlmProviderProfile[];
  profileRead: ReadStatus;
  connections: ModelConnection[];
  defaultProfileId: string | null;
  catalog: ConversationCatalog;
  catalogStatus: 'pending' | 'ready' | 'error';
  catalogWatchError: string | null;
  sessionStatuses: Record<string, ConversationSessionStatus>;
  readRunMarkers: Record<string, string>;
  markRunRead(sessionId: string, marker: string): void;
  statusError: string | null;
  pluginCatalog: PluginCatalogProjection;
  projection: SessionProjection | null;
  contextWindowReading: ContextWindowReading | null;
  rememberReadingAnchor(sessionId: string, anchor: Pick<ReadingPosition, 'key' | 'offset'> | null, sequence?: number): void;
  observeHistory(event: 'ready' | 'change' | 'closed', id?: string): void;
  childOutputs: ChildDeliveryIndex;
  retainedProjections(): SessionProjection[];
  loading: boolean;
  loadingPurpose: 'initialization' | 'session' | null;
  submitting: boolean;
  /** Transport feedback, never a transcript row or permission to start a second run. */
  messageSubmission: { sessionId: string; commandId: string; text: string; phase: 'sending' | 'accepted'; revision?: number } | null;
  localInputs: LocalInput[];
  catalogBusy: boolean;
  error: string | null;
  errorSource: StoreErrorSource | null;
  runtimeReady: boolean;
  initialize(runtimeReady?: Promise<void>): Promise<void>;
  refreshProfiles(): Promise<void>;
  refreshCatalog(): Promise<void>;
  watchCatalog(): () => void;
  retryCatalogWatch(): void;
  refreshPluginCatalog(): Promise<void>;
  startNewSession(projectId?: string | null): void;
  activateSession(sessionId: string): Promise<void>;
  selectModel(profileId: string, effort: LlmReasoningEffort | null, onlyFor?: {sessionId: string}): Promise<boolean>;
  setSubagentSettings(patches: Partial<AgentSettings>): Promise<void>;
  setCollaborationRole(role: 'standard' | 'planner'): Promise<void>;
  prepareDraftCollaboration(): Promise<void>;
  setMode(mode: 'minimal' | 'full'): Promise<CommandReply>;
  refresh(): Promise<void>;
  sendMessage(
    text: string,
    filesystemPaths?: PendingFilesystemPath[],
    pluginSelections?: PluginSelectionInput[],
    pastedTexts?: PastedTextInput[],
    onSessionCreated?: (sessionId: string) => void,
    pastedImages?: PastedImageInput[],
    planMode?: 'manual',
    retained?: RetainedMessageResources,
  ): Promise<CommandReply>;
  focusContext(
    task: string,
    filesystemPaths?: PendingFilesystemPath[],
    pluginSelections?: PluginSelectionInput[],
    pastedTexts?: PastedTextInput[],
    onSessionCreated?: (sessionId: string) => void,
    pastedImages?: PastedImageInput[],
    retained?: RetainedMessageResources,
  ): Promise<CommandReply>;
  setMessageFeedback(messageId: string, feedback: MessageFeedback | null): Promise<CommandReply>;
  editMessage(messageId: string, text: string, expectedRevision: number, submissionId?: string): Promise<CommandReply>;
  attachSessionDirectory(canonicalRoot: string): Promise<void>;
  detachSessionDirectory(workspaceId: string): Promise<void>;
  respondInteraction(response: string, interactionId?: string, submissionId?: string): Promise<CommandReply>;
  rebindHost(hostBinding: HostWindowBinding, target: { sessionId: string; runId: string; binding: HostWindowBinding }): Promise<CommandReply>;
  setPermissions(patches: UserSettings): Promise<CommandReply>;
  revokeAuthorization(authorityId: string): Promise<CommandReply>;
  respondApproval(decision: 'allow' | 'deny', authorizationScope: ShellAuthorizationScope | undefined, target: ApprovalIdentity & { sessionId: string }): Promise<CommandReply>;
  respondPlan(response: PlanResponse, target: PlanTarget, submissionId?: string): Promise<CommandReply>;
  reassessRun(sessionId: string, runId: string): Promise<CommandReply>;
  continueProvider(sessionId: string, runId: string): Promise<CommandReply>;
  continueRun(sessionId: string, runId: string, text: string): Promise<CommandReply>;
  cancelRun(sessionId: string, runId: string): Promise<CommandReply>;
  cancelTool(sessionId: string, runId: string, callId: string): Promise<CommandReply>;
  createProject(title: string, workspacePaths?: string[]): Promise<void>;
  updateProject(projectId: string, input: { title?: string; workspacePaths?: string[] }): Promise<void>;
  addProjectWorkspace(projectId: string, canonicalRoot: string): Promise<void>;
  removeProjectWorkspace(projectId: string, workspaceId: string): Promise<void>;
  getProjectWorkspacePaths(projectId: string): Promise<Array<{
    workspaceId: string;
    displayName: string;
    canonicalRoot: string;
  }>>;
  deleteProject(projectId: string, allowHistorySharing?: boolean): Promise<void>;
  updateSession(sessionId: string, input: { title?: string; projectId?: string | null }): Promise<void>;
  deleteSession(sessionId: string, source?: 'archived' | 'sidebar' | 'retryCleanup', inactivePreview?: string): Promise<void>;
  clearError(): void;
  clearInputError(submissionId: string | undefined): void;
}

export type StoreSet = (
  state: Partial<LocalAgentState> | ((state: LocalAgentState) => Partial<LocalAgentState>),
) => void;
export type StoreGet = () => LocalAgentState;

export interface StoreAccess {
  getState: StoreGet;
  setState: StoreSet;
}

export interface SubmissionView extends StoreAccess {
  currentGeneration(): number;
  freshRun(id: string, runId?: string): Promise<SessionProjection | null>;
}
