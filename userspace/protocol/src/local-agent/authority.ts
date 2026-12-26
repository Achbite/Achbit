import type { ShellAuthorizationScope } from '../permissions.js';
import type { JsonObject } from './versions.js';
import type { EffectKind } from './runtime.js';


export interface ShellAuthorizationProjection {
  authorityId: string;
  runId: string;
  scope: ShellAuthorizationScope;
  summary: string;
  context: JsonObject;
}

export interface EffectPreview {
  approvalReviewer?: 'user' | 'agent';
  /** Kernel-selected applicable policy; never inferred from effect labels by a reviewer. */
  reviewPolicy?: JsonObject;
  /** Why a previously supplied authority cannot authorize the newly prepared operation. */
  revalidation?: { authorityId: string; reason: 'revoked' | 'scopeChanged' | 'reviewUnavailable' | 'githubAuthentication' };
  /** Exact Kernel-prepared operation; the agent's reason is not execution authority. */
  operation?: { toolName: string; arguments: JsonObject; workspaceRoot?: string; executionScope?: string };
  authorizationScopes?: ShellAuthorizationScope[];
  fileAccess?: { read: string[]; write: string[] };
  review?: { decision: 'allow' | 'deny' | 'ask'; reason: string };

  summary: string;
  effects: EffectKind[];
  logicalTargets: string[];
  /** An explicit browser grant applies to subsequent page operations in this Session. */
  authorizationScope?: 'sessionBrowser' | ShellAuthorizationScope;
  /** Kernel-owned binding for a reusable Host Shell grant. */
  authorizationContext?: JsonObject;
}
