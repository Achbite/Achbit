/** A read-only, bounded view of one Kernel Host receipt. Neither Host nor a command
 * outcome may be inferred from the command, a path, localized text or today's settings. */
export interface HostShellReceipt {
  executionScope: 'host';
  commandOutcome: 'exited' | 'timedOut' | 'cancelled' | 'unknown';
  exitCode?: number | null;
  durationMs?: number;
  tempCleanup: 'failed' | 'removed';
  processReaped?: true;
  outputArchived?: true;
  cleanupOsError?: number;
  commandError?: { code: string };
  secondaryError?: { code: 'shell_cleanup_failed' };
  stdout?: string;
  stderr?: string;
  truncated?: true;
}

type RecordValue = Record<string, unknown>;
const object = (v: unknown): v is RecordValue => !!v && typeof v === 'object' && !Array.isArray(v);
const integer = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v);
const osCode = (v: unknown): v is number => integer(v) && v >= -2147483648 && v <= 2147483647;
const commandErrorCodes = ['bash_exit_nonzero', 'powershell_exit_nonzero', 'bash_timed_out', 'powershell_timed_out', 'tool_execution_cancelled'];
const codeOnly = (v: unknown, codes: string[]): boolean => object(v) && Object.keys(v).length === 1 && typeof v.code === 'string' && codes.includes(v.code);
const limit = 2000; // Exceptional summaries are not the archive or a dump of the nested output.
const keys = new Set(['executionScope', 'commandOutcome', 'exitCode', 'durationMs', 'tempCleanup', 'processReaped', 'outputArchived',
  'cleanupOsError', 'commandError', 'secondaryError', 'stdout', 'stderr', 'truncated']);
export function isHostShellReceipt(v: unknown): v is HostShellReceipt {
  return object(v) && Object.keys(v).every(k => keys.has(k)) && v.executionScope === 'host'
    && (v.commandOutcome === 'exited' ? integer(v.exitCode)
      : (v.commandOutcome === 'timedOut' || v.commandOutcome === 'cancelled' || v.commandOutcome === 'unknown')
        && (v.exitCode === null || v.exitCode === undefined))
    && (v.durationMs === undefined || integer(v.durationMs) && v.durationMs >= 0)
    && (v.tempCleanup === 'failed' || v.tempCleanup === 'removed')
    && (v.processReaped === undefined || v.processReaped === true) && (v.outputArchived === undefined || v.outputArchived === true)
    && (v.cleanupOsError === undefined || v.tempCleanup === 'failed' && osCode(v.cleanupOsError))
    && (v.secondaryError === undefined || v.tempCleanup === 'failed' && codeOnly(v.secondaryError, ['shell_cleanup_failed']))
    && (v.commandError === undefined || codeOnly(v.commandError, commandErrorCodes))
    && (v.truncated === undefined || v.truncated === true)
    && [v.stdout, v.stderr].every(s => s === undefined || typeof s === 'string' && s.length <= limit);
}

/** Reserved shapes must never fall back to copying raw details (even on an unknown
 * version, wrong scope, unrelated error, or malformed payload). */
export function hasHostShellEnvelope(v: unknown): boolean {
  return object(v) && object(v.details) && (Object.hasOwn(v.details, 'host') || Object.hasOwn(v.details, 'executionResult'));
}

type Source = { toolName: string; status: string; errorCode?: string; scope?: unknown; attemptId?: string };
const wireKeys = new Set(['v', 'commandOutcome', 'tempCleanup', 'processReaped', 'outputArchived', 'cleanupOsError', 'secondaryError']);
function hostOutput(out: RecordValue) {
  return out.executionScope === 'host' && !(object(out.details) && 'sandbox' in out.details)
    && (!object(out.environment) || out.environment.executionScope === undefined || out.environment.executionScope === 'host');
}

/** Decode the two known formats into exactly the same fields for Session, history and
 * the model. Do not return a reference to either nested object or an archive path. */
export function readHostShellReceipt(source: Source, value: unknown): HostShellReceipt | undefined {
  if (!['bash', 'powershell'].includes(source.toolName) || !['completed', 'failed', 'cancelled', 'indeterminate'].includes(source.status)
    || source.scope !== undefined && source.scope !== 'host' || !object(value) || !object(value.details) || 'sandbox' in value.details) return;
  const { details } = value;
  let out: RecordValue = value;
  let fields: RecordValue;
  if ('host' in details) {
    const host = details.host;
    if (!hostOutput(value) || 'executionResult' in details || !object(host) || host.v !== 1 || !Object.keys(host).every(k => wireKeys.has(k))) return;
    const { v: _version, ...facts } = host;
    fields = facts;
  } else {
    // Only the legacy post-execution, scratch-removal wrapper has this shape. A
    // shell_cleanup_failed/process-tree error with an exitStatus string is NOT it.
    const inner = details.executionResult;
    if (source.status !== 'failed' || source.errorCode !== 'shell_cleanup_failed' || value.stage !== 'execution'
      || value.executionScope !== undefined && value.executionScope !== 'host'
      || !object(inner) || (inner.outcome !== 'completed' && inner.outcome !== 'failed') || !object(inner.output) || !hostOutput(inner.output)
      || source.attemptId !== undefined && inner.invocationId !== undefined && inner.invocationId !== source.attemptId) return;
    out = inner.output;
    const code = object(inner.error) ? inner.error.code : undefined;
    if (inner.outcome === 'completed' ? inner.error != null
      : code !== `${source.toolName}_exit_nonzero` && code !== `${source.toolName}_timed_out` && code !== 'tool_execution_cancelled') return;
    if (typeof out.timedOut !== 'boolean' || out.success !== undefined && typeof out.success !== 'boolean'
      || out.success === true && (out.timedOut || out.exitCode !== 0 || inner.outcome !== 'completed')
      || inner.outcome === 'completed' && (out.timedOut || out.exitCode !== 0 && out.exitCode != null)) return;
    fields = { tempCleanup: 'failed', commandOutcome: out.timedOut ? 'timedOut' : code === 'tool_execution_cancelled' ? 'cancelled'
      : integer(out.exitCode) ? 'exited' : 'unknown', ...(code ? { commandError: { code } } : {}) };
  }
  if (source.status === 'completed' && (fields.tempCleanup === 'failed' || fields.commandOutcome !== 'exited' || out.exitCode !== 0)
    || fields.commandOutcome === 'timedOut' && out.timedOut !== true || out.timedOut === true && fields.commandOutcome !== 'timedOut'
    || out.timedOut !== undefined && typeof out.timedOut !== 'boolean'
    || out.truncated !== undefined && typeof out.truncated !== 'boolean') return;
  const facts: RecordValue = { ...fields, executionScope: 'host' };
  if (Object.hasOwn(out, 'exitCode')) facts.exitCode = out.exitCode;
  if (Object.hasOwn(out, 'durationMs')) facts.durationMs = out.durationMs;
  if (out.truncated === true) facts.truncated = true;
  for (const key of ['stdout', 'stderr'] as const) {
    const stream = out[key];
    if (stream === undefined || stream === '') continue;
    if (typeof stream !== 'string') return;
    facts[key] = stream.length > limit ? stream.slice(-limit).replace(/^[\uDC00-\uDFFF]/u, '') : stream;
    if (stream.length > limit) facts.truncated = true;
  }
  return isHostShellReceipt(facts) ? facts : undefined;
}
