import type { RunProjection } from './projections.js';
import type { LocalAgentError } from './diagnostics.js';



/** Ordinary catalog and projection views deliberately omit canonicalRoot. */
export interface WorkspaceBindingDisplay {
  workspaceId: string;
  displayName: string;
}

/** Only the explicit workspace picker/management surface may consume this view. */
export interface WorkspaceManagementRecord extends WorkspaceBindingDisplay {
  canonicalRoot: string;
  createdAt: string;
}

export interface ConversationProject {
  id: string;
  title: string;
  workspaceBindings: WorkspaceBindingDisplay[];
  createdAt: string;
  updatedAt: string;
}

export interface ConversationSessionSummary {
  id: string;
  title: string;
  projectId?: string;
  profileId?: string;
  workspaceBindings: WorkspaceBindingDisplay[];
  createdAt: string;
  updatedAt: string;
}

/** Compact Session facts for navigation; reading these does not start a run. */
export interface ConversationSessionStatus {
  sessionId: string;
  revision: number;
  run: Pick<RunProjection, 'runId' | 'status' | 'waitingReason'> | null;
}

export interface ConversationCatalog {
  projects: ConversationProject[];
  sessions: ConversationSessionSummary[];
  deletionFailures?: { sessionId: string; title: string; message: string }[];
}

export interface ConversationCatalogManagement extends ConversationCatalog {
  workspaces: WorkspaceManagementRecord[];
}

/**
 * Message-level reference to a Host-resolved filesystem object. Host canonical paths remain
 * private; Provider requests receive the corresponding logical workspace handle and path.
 * A reference is an address, not a project binding or an access grant. Ordinary paths
 * retain their original target; source=pastedText identifies an imported read-only snapshot.
 */
export type FilesystemReference = {
  referenceId: string;
  workspaceId: string;
  logicalPath: string;
  displayName: string;
} & (
  | {
      kind: 'file';
      mediaType: string;
      byteLength: number;
      source?: 'pastedText';
    }
  | {
      kind: 'directory';
      mediaType?: never;
      byteLength?: never;
    }
);

export type PluginUri = `plugin://${string}@${string}`;

export interface PluginCatalogItem {
  source: 'builtin' | 'mounted';
  category: 'functional' | 'reference';
  management?: {key: 'plugins.disabled' | 'plugins.sources' | 'mcp.servers' | 'skills.mounts'; id: string; path?: string};
  contributionKind: 'skill' | 'mcp' | 'cli' | 'host';
  discovery: 'default' | 'searchOnly';
  reference?: {toolName:'skill.read'|'doc.read';name:string};
  uri: PluginUri;
  displayName: string;
  shortDescription: string;
  iconRef?: string;
  activationMediaTypes: string[];
  enabled: boolean;
  available: boolean;
  error?: LocalAgentError;
}

export interface PluginCatalogProjection {
  revision: string;
  plugins: PluginCatalogItem[];
  /** The executing Host can request reader setup during the turn for these unbound file types. */
  setupMediaTypes?: string[];
}

export interface GuidanceReference {
  referenceId: string; uri: string; label: string; toolName: 'skill.read' | 'doc.read'; name: string;
}

export interface PluginSelectionInput {
  selectionId: string;
  uri: PluginUri;
  label: string;
}

/** A Kernel preparation input may carry the prior raw registration ID from a Session snapshot. */
export interface PreparedPluginSelection extends PluginSelectionInput {
  previousMcpRegistration?: string;
}

export interface SelectedPluginSnapshot {
  catalogRevision: string;
  plugins: Array<{
    uri: PluginUri;
    pluginArtifactRef: string;
    pluginInstanceRef: string;
    extensionGenerationRef: string;
    capabilityRefs: string[];
    /** Mounted Skill entry for an ordinary permission-checked fs.read. */
    skillEntryPath?: string;
  }>;
}
