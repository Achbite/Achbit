import type { InteractionProjection } from './localAgent.js';

export const PROJECT_DELIVERY_MODES = ['notify', 'text', 'work'] as const;
export type ProjectDeliveryMode = typeof PROJECT_DELIVERY_MODES[number];

export function isProjectDeliveryMode(value: unknown): value is ProjectDeliveryMode {
  return PROJECT_DELIVERY_MODES.some(mode => mode === value);
}

/** Durable project collaboration on the authenticated conversation Host. */
export type MemberRetirementPolicy = 'whenIdle' | 'afterCurrent' | 'stop';
export interface MemberRetirementReceipt {
  memberId: string; operationId?: string | null; state: 'blocked' | 'draining' | 'stopping' | 'retired'; revision: number;
  affectedAttempts: Array<{taskId:string; attemptId:string; status:string}>;
  pendingDependencies: Array<{kind:string; id:string}>;
}
export type CollaborationAgentKind = 'native' | 'pi' | 'dsh' | 'codex' | 'custom';

export interface CollaborationRegistration {
  id: string;
  name: string;
  kind: CollaborationAgentKind;
  enabled: boolean;
  executable: string;
  accountHome?: string;
  /** Host identity of a newly created external registration; absent on legacy entries. */
  instanceId?: string;
  pendingRemoval?: boolean;
  accountProfile?: 'managed' | 'official';
  transport?: 'native-protocol' | 'oneshot-stdio' | 'antigravity-headless';
  providerProfile?: string;
  expectedEndpoint?: string;
  officialSubagents?: 'allowed' | 'disabled';
  executionMode?: 'managed' | 'vendor';
  vendorExecutionAvailable?: boolean;
  launchMode?: 'managed' | 'manual';
  args?: string[];
  timeoutMs?: number;
  model: string;
  effort: string;
  networkAccess: boolean;
  probe?: {
    status: 'verified' | 'failed';
    revision: number;
    verifiedAt: string;
    details?: Record<string, unknown>;
    reason?: string;
  };
  revision: number;
}

export interface RegistrationReference {
  kind: 'member' | 'team' | 'template' | 'attempt';
  id: string | null;
  name: string | null;
  projectId?: string;
  projectName?: string;
  sessionId?: string | null;
  sessionName?: string | null;
  templateId?: string;
  templateName?: string;
  taskId?: string;
}
export type RegistrationRemovalReceipt =
  | {status: 'ready' | 'blocked'; instanceId: string; references: RegistrationReference[]}
  | {status: 'removed'; references: []};

export type ExternalAccountAction = 'status' | 'login' | 'cancel' | 'usage' | 'logout';
export interface ExternalMemberAccountTarget {
  accountTarget: 'member';
  projectId: string;
  scopeSessionId: string;
  memberId: string;
  instanceId: string;
}
export interface ExternalAccountReceipt {
  accountScope?: 'member';
  memberId?: string;
  scopeSessionId?: string;
  registrationId: string;
  provider: 'codex' | 'dsh';
  state: 'signedIn' | 'signedOut' | 'pending' | 'cancelled' | 'expired' | 'failed' | 'unknown';
  accountProfile?: 'official' | 'managed';
  executionBinding?: 'unavailable' | 'member';
  sharedLogin?: boolean;
  canSignOut?: boolean;
  /** Echo on sign-out to keep confirmation bound to the registration that reported this account. */
  logoutTarget?: {instanceId: string; expectedRevision: number};
  account?: { type?: string | null; label?: string | null; plan?: string | null };
  login?: { attemptId: string; url?: string };
  usage?: {
    kind: 'rateLimits' | 'balance';
    windows?: { label: string; usedPercent: number; windowMinutes?: number | null; resetsAt?: number | null }[];
    credits?: { label: string; hasCredits: boolean; unlimited: boolean; balance?: string | null }[];
    balances?: { currency: string; wallet: 'bonus' | 'recharge'; total: string }[];
  };
  error?: string;
}

export interface CollaborationTemplateMember {
  id: string;
  name: string;
  registrationId?: string;
  roleDescription?: string;
  firstWork?: 'assignment'|'inbox';
  model?: string;
  effort?: string;
  managerId?: string;
  contacts?: string[];
  subscriptions?: string[];
  canDelegate?: boolean;
  canBroadcast?: boolean;
  sendTypes?: string[];
  receiveTypes?: string[];
}
export interface CollaborationTemplate {
  failureReviewerRoleId?: string;
  id: string;
  name: string;
  revision: number;
  members: CollaborationTemplateMember[];
}

export type ClassicRoleModels = {planner?:string; reviewer?:string; workers?:(string | null)[]};
export type RoleBinding = {id:string; registrationId:string; model?:string; effort?:string; roleDescription?:string};

export interface ClassicTeam {
  reviewRoleConfigured?: boolean;
  plannerId: string;
  workerIds: string[];
  reviewerId: string;
  subagentLimit: number;
}

export interface CollaborationMember {
  templateMemberKey?: string;
  classicTeam?: ClassicTeam;
  plannerMandate?: boolean;
  failureReviewerId?: string;
  failureReviewerSource?: 'user'|'coordinator';
  lifecycle?: 'active' | 'draining' | 'stopping' | 'retired';
  historicalSessionId?: string;
  templateId?: string;
  templateRevision?: number;
  templateModel?: string;
  templateEffort?: string;
  registrationRevision?: number;
  registrationDefaults?: CollaborationRegistration;
  id: string;
  name: string;
  registrationId: string;
  sessionId?: string;
  managerId?: string;
  roleDescription?: string;
  firstWork?: 'assignment'|'inbox';
  model?: string;
  effort?: string;
  contacts: string[];
  enabled: boolean;
  canDelegate: boolean;
  canBroadcast: boolean;
  sendTypes?: string[];
  receiveTypes?: string[];
  subscriptions: string[];
  revision: number;
}

export type CollaborationTaskStatus = 'queued' | 'running' | 'waiting' | 'succeeded' | 'failed' | 'cancelled';

/** A business letter authored or consumed by this attempt. Sequence belongs to its scoped bus. */
export interface CollaborationAttemptCommunication {
  messageId: string;
  sequence: number;
  createdAt: string;
  /** Native intake or confirmed external offer time. A direct mailbox ACK supplies its own time. */
  receivedAt?: string;
  /** This confirmed delivery was reserved to wake or resume the attempt. Reader only. */
  readerInput?: true;
  direction: 'sent' | 'received';
  type: string;
  sender: {id: string; name: string};
  recipients: {id: string; name: string}[];
  text: string;
  replyTo?: string;
}

/** Ordered facts for one attempt. Text is an excerpt of public output or a provider summary. */
export interface CollaborationAttemptActivity {
  vendorChildren?: {sessionId:string; state?:string}[];
  /** Only a verified human input received through the native Achbit Session. */
  source?: 'achbit.userInput' | 'achbit.incompleteAcpOutput';
  role?: 'assistant' | 'user';
  /** Bound vendor history sequence; distinct from the Achbit task or attempt ID. */
  vendorTurn?: number;
  phase?: 'turnStart' | 'final';
  sequence: number;
  createdAt: string;
  kind: 'tool' | 'reasoning' | 'message';
  state: 'requested' | 'running' | 'completed' | 'failed' | 'cancelled' | 'denied' | 'indeterminate' | 'skipped' | 'expired';
  itemId?: string;
  /** First line of a displayable Shell command, available in scoped member history. */
  commandPreview?: string;
  /** Bounded recorded file path or search query in the scoped member reader. */
  inputPreview?: string;
  label?: string;
  text?: string;
}

export interface CollaborationSupervision {
  status: 'assigned' | 'human';
  taskId: string;
  attemptId: string;
  reason: string;
  ownerId?: string;
  triageTaskId?: string;
  ownerRole?: 'specialist' | 'coordinator';
  coordinatorId?: string;
  escalationMessageId?: string;
  escalationDeliveryId?: string;
  messageId?: string;
  deliveryId?: string;
  inspectedBy?: string;
}

/** Trusted ingress attribution, for the Achbit reader only. */
export type CollaborationInputOrigin = 'user' | 'agent' | 'system';

export interface CollaborationAttempt {
  /** From the recorded attempt.queued receipt, not inferred from assignment text. */
  readerDispatch?: 'retry' | 'revision';
  readerDispatchOrigin?: CollaborationInputOrigin;
  /** Optional recorded transition times in member.history. */
  startedAt?: string;
  completedAt?: string;
  /** Bounded public outcome for a failed assignment or terminal investigation in a scoped summary. */
  outcomePreview?: string;
  historySource?: {kind: 'official' | 'unavailable'; driver: string; sessionId?: string; model?: string; reason?: string};
  /** Effective backend reported only after the managed runner verifies its process. */
  executionBackend?: {kind: 'achbit-windows-lpac'; transport: 'oneshot-stdio' | 'native-protocol'; workspaceAccess: 'readOnly'; networkAccess: boolean} | {kind:'vendor-cli'; transport:'native-protocol'; permissions:'vendor'};
  deliveryItemId?: string;
  commandEvidence?: Array<{ itemId: string; status: 'failed' | 'declined' | 'completed'; exitCode?: number; reportedDiagnostic?: string }>;
  supervision?: CollaborationSupervision;
  review?: { decisionId: string; status: 'pending'|'accepted'|'revisionRequested'; note?: string;
    classicWaiting?: boolean;
    classicHandoffFailed?: boolean;
    classicReport?: {ownerId: string; reviewerId: string; workerId: string; taskId: string; attemptId: string};
    opinionStatus?: 'waiting'|'ready'|'blocked'; opinionTaskId?:string; opinionReason?:string;
    ownerId?: string | null; inspectedBy?: string; decidedBy?: string; wakeTaskId?: string;
    recovery?: { failedWakeTaskId: string; failedWakeAttemptId: string; reason: string | null } };
  dutyReadOnly?: boolean;
  id: string;
  status: CollaborationTaskStatus;
  sessionId?: string;
  runId?: string;
  result?: string;
  replyTo?: string;
  registrationRevision: number;
  registration: CollaborationRegistration;
  sources?: {
    templateId?: string;
    templateRevision?: number;
    registrationRevision: number;
    memberRevision: number;
    model: 'attempt' | 'member' | 'template' | 'registration' | 'runtime';
    effort: 'attempt' | 'member' | 'template' | 'registration' | 'runtime';
  };
}

export interface CollaborationTask {
  deliverTo?: string;
  deliveryMode?: ProjectDeliveryMode;
  classic?: ClassicTeam & {stage:'plan'|'execute'|'review'; orderId:string; coordinatorId:string};
  /** From task.created in scoped member history; absent on unverified legacy records. */
  inputOrigin?: CollaborationInputOrigin;
  /** Recorded task.created time in member.history when available. */
  createdAt?: string;
  supervises?: {taskId:string; attemptId:string; memberId:string};
  reviewWake?: boolean;
  inboxWake?: boolean;
  deliveryReviewerId?:string;
  failureReviewerId?:string;
  id: string;
  title: string;
  memberId: string;
  opinionFor?: { requestedBy: string; question?: string } & (
    { messageId: string; taskId?: never; attemptId?: never; decisionId?: never; proposal?: never; sessionId?: never; runId?: never } |
    { taskId: string; attemptId: string; decisionId: string; proposal?: string; sessionId?: never; runId?: never } |
    { sessionId: string; runId: string; proposal: string; taskId?: never; attemptId?: never; decisionId?: never });
  requestedBy?: string;
  cancelRequested?: boolean;
  status: CollaborationTaskStatus;
  dependsOn: string[];
  attempts: CollaborationAttempt[];
}

/** One page of one tool call. Offsets count Unicode code points. */
export interface CollaborationToolPart {
  projectId: string; scopeSessionId: string; memberId: string; taskId: string; attemptId: string;
  itemId: string; part: 'input' | 'output'; available: boolean; text: string; nextOffset: number | null;
}

export type CollaborationMemberHistoryCursor = { createdSequence: number; taskId: string };

export interface CollaborationMemberHistory {
  projectId: string;
  sessionId: string;
  member: Pick<CollaborationMember, 'id' | 'name'> & Partial<CollaborationMember> & {historical?: true};
  tasks: CollaborationTask[];
  throughSequence: number;
  nextBefore?: CollaborationMemberHistoryCursor | null;
  revision?: string;
  unchanged?: boolean;
  focusedTask?: CollaborationTask;
}

export interface CollaborationBusFilter {
  /** Any case-insensitive literal term may match a bus key or business text. */
  terms?: string[];
  category?: 'communication' | 'state';
  objectId?: string;
  messageType?: string;
  tag?: string;
}
export interface CollaborationBusDetail {
  event: CollaborationEvent;
  payload: Record<string, unknown>;
  deliveries: {deliveryId: string; recipientId: string; state: string; reason?: string; boundary?: string}[];
  result?: {taskId: string; attemptId: string; text: string};
}
export interface CollaborationEvent {
  deliveryMode?: ProjectDeliveryMode;
  eventRef?: string;
  scopeSessionId?: string;
  category?: 'communication' | 'state';
  summary?: string;
  messageId?: string;
  deliveryId?: string;
  replyTo?: string;
  tags?: string[];
  senderId?: string;
  recipientIds?: string[];
  messageType?: string;
  fromStatus?: string;
  toStatus?: string;
  sequence: number;
  type: string;
  memberId?: string;
  taskId?: string;
  attemptId?: string;
  payload: Record<string, unknown>;
  createdAt: string;
}

export interface CollaborationRule {
  id: string;
  name: string;
  targetId: string;
  source: 'event' | 'timer';
  eventType: string;
  tag: string;
  enabled: boolean;
  revision: number;
  intervalSeconds?: number;
  lastOccurrence?: string;
  lastSequence?: number;
}

export interface CollaborationReviewRoute {
  messageType: string;
  reviewerId: string;
  enabled: boolean;
  revision: number;
  timeoutSeconds?: number;
}
export interface CollaborationMessageReview {
  messageId: string;
  messageType: string;
  senderId: string;
  recipientIds: string[];
  reviewerId: string;
  routeRevision: number;
  taskId?: string;
  reviewAttemptId?: string;
  status: 'pending' | 'passed' | 'revise' | 'invalidated';
  reason?: string;
  submittedAt: string;
  expiresAt: string;
}

export interface CollaborationEvidenceRequest {
  id: string;
  projectId: string;
  memberId: string;
  taskId: string;
  attemptId: string;
  method: 'GET' | 'HEAD';
  url: string;
  reason: string;
  expiresAt: number;
  status: 'human' | 'model' | 'reviewing' | 'approved' | 'executing';
}

export interface CollaborationFileApprovalSummary {
  approvalId: string;
  memberId: string;
  taskId: string;
  attemptId: string;
  operation: 'write';
  state: 'human' | 'model' | 'reviewing' | 'approved' | 'executing' | 'completed' | 'denied' | 'cancelled' | 'expired' | 'failed';
}
export interface CollaborationFileApproval extends CollaborationFileApprovalSummary {
  requestId: string;
  target: string;
  reason: string;
  bytes: number;
  sha256: string;
  originalSha256?: string | null;
  authority?: string | null;
  preview?: string | null;
  note?: string | null;
}
export interface CollaborationVendorInput extends InteractionProjection {
  scopeSessionId: string;
  memberId: string;
  taskId: string;
  attemptId: string;
  vendorSessionId: string;
  vendorTurnId: string;
  vendorRequestId: string | number;
}

export interface CollaborationSnapshot {
  teamRelations?: Array<{from:string; to:string} & ({kind:'report'} | {kind:'contact';mutual:boolean})>;
  teamRoutes?: Array<{from:string; to:string; question:boolean; message?:boolean; delegate:boolean}>;
  pendingVendorInputs?: CollaborationVendorInput[];
  busEventCount?: number;
  failureReviewerCandidates?: string[];
  pendingFileApprovals?: CollaborationFileApprovalSummary[];
  retiredMembers?: CollaborationMember[];
  allowCustomMembers?: boolean;
  scopeSessionId?: string;
  snapshotRevision?: string;
  hasEarlierEvents?: boolean;
  evidenceRequests?: CollaborationEvidenceRequest[];
  reviewRoutes?: CollaborationReviewRoute[];
  messageReviews?: CollaborationMessageReview[];
  projectId: string;
  throughSequence: number;
  members: CollaborationMember[];
  tasks: CollaborationTask[];
  waiting: Array<{memberId: string; runId: string; replyTo: string; requestId: string}>;
  events: CollaborationEvent[];
  rules: CollaborationRule[];
}

export interface CollaborationDelivery {
  deliveryMode?: ProjectDeliveryMode;
  reviewStatus?: string;
  deliveryId: string;
  messageId: string;
  sequence: number;
  from: string;
  to: string;
  text: string;
  type: string;
  tags: string[];
  replyTo?: string;
}

export interface CollaborationEventsPage {
  hasEarlierEvents?: boolean;
  /** The Host searched the scope before applying this page's cursors. */
  termsApplied?: boolean;
  throughSequence: number;
  events: CollaborationEvent[];
}

export interface CollaborationInbox {
  throughSequence: number;
  deliveries: CollaborationDelivery[];
}

type Project = {projectId: string; scopeSessionId?: string};
type Session = Project & {sessionId: string; runId: string};
type Task = Project & {taskId: string};
type Attempt = Task & {attemptId: string};
type Save<T> = {entity: T; expectedRevision: number};

export type CollaborationUserCommand =
  | {action: 'registry.list' | 'template.list'}
  | {action: 'template.delete'; templateId: string; expectedRevision: number; requestId: string}
  | ({action: 'template.save'} & Save<CollaborationTemplate>)
  | ({action: 'template.apply'; bindings?:RoleBinding[]; templateId: string; templateRevision: number; requestId: string; managerId?: string; rememberAsDefault?:boolean} & Project)
  | ({action: `registry.account.${ExternalAccountAction}`; id: string; attemptId?: string; locale?: string; timezoneOffsetSeconds?: number;
      logoutTarget?: ExternalAccountReceipt['logoutTarget']} & (ExternalMemberAccountTarget | {accountTarget?:never}))
  | {action: 'registry.resolve' | 'registry.probe'; id: string}
  | {action: 'registry.remove.preview' | 'registry.remove'; id: string; expectedRevision: number; instanceId: string}
  | ({action: 'registry.save'} & Save<CollaborationRegistration>)
  | ({action: 'project.snapshot'; afterRevision?: string; waitMs?: number} & Project)
  | ({action: 'bus.query'; scopeSessionId: string; afterSequence?: number; beforeSequence?: number; limit?: number} & CollaborationBusFilter & Project)
  | ({action: 'bus.detail'; scopeSessionId: string} & ({sequence: number; messageId?: never; eventRef?:never} | {messageId: string; sequence?: never; eventRef?:never} | {eventRef:string; sequence?:never; messageId?:never}) & Project)
  | ({action: 'team.setFailureReviewer'; reviewerId:string|null; scopeSessionId:string; requestId:string} & Project)
  | ({action: 'team.setClassic'; bindings?:RoleBinding[]; scopeSessionId:string; enabled:boolean; requestId:string; plannerId?:string; workerIds?:string[]; reviewerId?:string; templateId?:string; templateRevision?:number; roleModels?:ClassicRoleModels} & Project)
  | ({action: 'team.setCustomizationPolicy'; scopeSessionId: string; enabled: boolean; requestId: string} & Project)
  | ({action: 'team.activate'; scopeSessionId: string} & Project)
  | ({action: 'member.history'; scopeSessionId: string; memberId: string; limit?: number; before?: CollaborationMemberHistoryCursor; focusTaskId?: string; ifRevision?: string} & Project)
  | ({action: 'evidence.decide'; approvalId: string; decision: 'allow' | 'deny'} & Project)
  | ({action: 'reviewRoute.save'; rememberAsDefault?: boolean; expectedRevision: number; entity: Omit<CollaborationReviewRoute,'revision'>} & Project)
  | ({action: 'member.retire'; scopeSessionId: string; memberId: string; expectedRevision: number; requestId: string; policy: MemberRetirementPolicy; replacementMemberId?:string; rememberAsDefault?: boolean} & Project)
  | ({action: 'member.save'; adoptRegistration?: boolean; rememberAsDefault?: boolean; reciprocalContacts?:Array<{id:string;revision:number}>} & Project & Save<CollaborationMember>)
  | ({action: 'rule.save'; rememberAsDefault?: boolean} & Project & Save<CollaborationRule>)
  | ({action: 'rule.preview'; ruleId: string} & Project)
  | ({action: 'task.create'; deliverTo?: string; deliveryMode?: ProjectDeliveryMode; requiredForAcceptance?: boolean; memberId: string; title: string; requestId: string; referenceIds?: string[]; dependsOn?: string[]; scopeSessionId?: string} & Project)
  | ({action: 'task.retry' | 'task.cancel'; requestId: string; attemptId?: string} & Task)
  | ({action: 'vendor.input.respond'; scopeSessionId: string; memberId: string; interactionId: string; vendorSessionId: string; vendorTurnId: string; vendorRequestId: string | number; response: string; requestId: string} & Attempt)
  | ({action: 'file.decide'; scopeSessionId: string; memberId: string; approvalId: string; decision: 'allow' | 'deny'; requestId: string} & Attempt)
  | ({action: 'task.review'; decisionId: string; decision: 'accept' | 'revise'; note?: string; requestId: string} & Attempt)
  | ({action:'attempt.requests.list';scopeSessionId:string;memberId:string;beforeSequence?:number} & Attempt)
  | ({action:'attempt.request.read';scopeSessionId:string;memberId:string;providerRequestId:string;messageIndex?:number;messageOffset?:number;offset?:number} & Attempt)
  | ({action: 'attempt.tool.read'; scopeSessionId: string; memberId: string; itemId: string; part: 'input' | 'output'; offset?: number} & Attempt)
  | ({action: 'attempt.read'; afterActivityCursor?: string; beforeActivitySequence?: number; beforeCommunicationSequence?: number; waitMs?: number} & Attempt & ({scopeSessionId?: never; memberId?: never} | {scopeSessionId: string; memberId: string}))
  | ({action: 'pairing.issue'; memberId: string} & Attempt)
  | ({action: 'pairing.revoke'; pairingId: string} & Project)
  | ({action: 'events.read'; afterSequence: number; beforeSequence?: number; waitMs?: number} & Project)
  | ({action: 'source.ingest'; requestId: string; source: string; sourceId: string; text: string; tags?: string[]} & Project);

/** Session transport binds the acting member to its actual session and run. */
export type CollaborationSessionCommand =
  | ({action:'project.accept'; requestId:string} & Session)
  | ({action: 'task.create'; deliverTo?: string; deliveryMode?: ProjectDeliveryMode; requiredForAcceptance?: boolean; member: string; title: string; requestId: string; referenceIds?: string[]; dependsOn?: string[]} & Session)
  | {action: 'project.context'; sessionId: string; runId: string}
  | ({action: 'coordinator.bind'} & Session)
  | ({action: 'member.bind'; memberId: string; sessionId: string} & Project)
  | {action: 'native.next'; waitMs?: number}
  | {action: 'native.recover'}
  | {action: 'native.parkRecovered'; sessionId: string; runId: string; replyTo: string; checkpoint: string}
  | ({action: 'native.bind'; sessionId: string; runId: string} & Attempt)
  | ({action:'team.setFailureReviewer'; requestId:string} & ({reviewerId:string}|{templateId:string;roleId:string}) & Session)
  | ({action: 'member.configureModel'; member: string; model?: string; effort?: import('./llm.js').LlmReasoningEffort | 'inherit'; requestId: string} & Session)
  | ({action: 'task.opinion'; reviewerId: string; question?: string; requestId: string} & Session & (
    {taskId: string; attemptId: string; proposal?: string} | {taskId?: never; attemptId?: never; proposal: string}))
  | ({action: 'native.fail'; result: string} & Attempt)
  | ({action: 'message.send'; deliveryMode?: ProjectDeliveryMode; to: string[]; text: string; requestId: string; replyTo?: string;
      type?: string; tags?: string[]; broadcast?: boolean; subscribers?: boolean} & Session)
  | ({action: 'message.wait' | 'message.recv'; from?: string; replyTo?: string; waitMs?: number} & Session)
  | ({action: 'message.ack'; deliveryId: string} & Session)
  | ({action: 'message.await'; replyTo: string; requestId: string} & Session)
  | (Extract<CollaborationUserCommand, {action: 'task.create' | 'task.cancel' | 'task.retry' | 'task.review' | 'attempt.read'}> & Session);
