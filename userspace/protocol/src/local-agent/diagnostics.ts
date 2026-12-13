export interface ErrorDiagnostics {
  source: string;
  phase: string;
  category: string;
  retryable: boolean;
  causes: Array<{ message: string; kind?: string; osCode?: number }>;
  isConnect?: boolean;
  isTimeout?: boolean;
  isBody?: boolean;
  stopReason?: string;
  archivePath?: string;
  providerError?: { code?: string; type?: string; status?: string; httpStatus?: number; retryDirective?: string; retryAt?: number };
  secondary?: Array<{ code: string; message: string }>;
}

export interface LocalAgentError {
  code: string;
  message: string;
  /** Absent on historical records whose producer did not collect diagnostics. */
  diagnostics?: ErrorDiagnostics;
}

export interface ProviderAttemptFact {
  providerRequestId: string;
  providerAttemptId: string;
  attempt: number;
  purpose: 'agent' | 'contextCompaction' | 'approvalReview';
  phase: 'started' | 'completed' | 'failed' | 'retryWaiting';
  error?: LocalAgentError;
  retryAt?: string;
  timing?: ProviderAttemptTiming;
}

export interface ProviderTextSegmentTiming {
  outputItemId: string;
  outputIndex?: number;
  startedAt: string;
  endedAt?: string;
  durationMs?: number;
  characters: number;
  outcome?: 'completed' | 'interrupted';
}

export interface ProviderAttemptTiming {
  clockDomain: string;
  startedAt: string;
  completedAt?: string;
  durationMs?: number;
  textSegments?: ProviderTextSegmentTiming[];
  firstContentAt?: string;
  firstContentMs?: number;
  firstContentKind?: 'text' | 'tool' | 'reasoning';
  firstTextAt?: string;
  firstTextMs?: number;
}

export interface RunTimingFact {
  clockDomain: string;
  acceptedAt: string;
  startedAt?: string;
  firstResponseAt?: string;
  firstResponseKind?: 'text' | 'tool';
  firstResponseMs?: number;
  firstTextAt?: string;
  firstTextMs?: number;
  settledAt?: string;
  totalMs?: number;
  responseElapsedMs?: number;
  coverage: 'complete' | 'partial';
}

export interface RunFailureSnapshot {
  revision: number;
  phase: string;
  error: LocalAgentError;
  providerRequestId?: string;
  providerAttemptIds: string[];
  lastMessageId?: string;
  toolRecordIds: string[];
  pendingCallIds: string[];
  queuedMessageIds: string[];
  planRef: { planId: string; revision: number } | null;
}
