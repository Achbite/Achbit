/** Bounded native workspace execution facts. Never infer these from command text,
 * stderr, today's settings or an earlier attempt. Unknown versions stay in the raw record. */
export interface SandboxDiagnostic {
  v: 1;
  selectedBackend: string;
  actualBackend?: string;
  phase: 'resolve' | 'policy' | 'launch' | 'run' | 'cleanup';
  operation: string;
  commandStarted: 'no' | 'yes' | 'unknown';
  networkGranted: boolean;
  mxcProbe?: {
    tier: string | null;
    denyPaths: boolean;
    enumeratePaths: boolean;
    hostLoopbackIngress: boolean;
    nativeCapture: boolean;
  };
  reasonCode?: string;
  nativeError?: { domain: 'errno' | 'win32' | 'hresult'; code: number };
  processReaped?: boolean;
  outputArchived?: boolean;
  tempCleanup?: 'removed' | 'failed';
}
const object = (v: unknown): v is Record<string, unknown> => !!v && typeof v === 'object' && !Array.isArray(v);
const identifier = (v: unknown): v is string => typeof v === 'string' && /^[a-zA-Z0-9_-]{1,96}$/u.test(v);
const keys = new Set(['v', 'selectedBackend', 'actualBackend', 'phase', 'operation', 'commandStarted', 'networkGranted', 'reasonCode', 'nativeError', 'processReaped', 'outputArchived', 'tempCleanup', 'mxcProbe']);
export function isSandboxDiagnostic(v: unknown): v is SandboxDiagnostic {
  if (!object(v) || v.v !== 1 || !Object.keys(v).every(k => keys.has(k))) return false;
  const native = v.nativeError;
  const probe = v.mxcProbe;
  if (probe !== undefined && (v.selectedBackend !== 'windows-mxc'
    || (v.actualBackend !== undefined && v.actualBackend !== v.selectedBackend)
    || !object(probe) || Object.keys(probe).length !== 5
    || (probe.tier !== null && !identifier(probe.tier))
    || typeof probe.denyPaths !== 'boolean' || typeof probe.enumeratePaths !== 'boolean'
    || typeof probe.hostLoopbackIngress !== 'boolean' || typeof probe.nativeCapture !== 'boolean')) return false;
  return identifier(v.selectedBackend) && (v.actualBackend === undefined || identifier(v.actualBackend))
    && typeof v.phase === 'string' && ['resolve', 'policy', 'launch', 'run', 'cleanup'].includes(v.phase) && identifier(v.operation)
    && typeof v.commandStarted === 'string' && ['no', 'yes', 'unknown'].includes(v.commandStarted) && typeof v.networkGranted === 'boolean'
    && (v.reasonCode === undefined || identifier(v.reasonCode))
    && (v.tempCleanup === undefined || v.tempCleanup === 'removed' || v.tempCleanup === 'failed')
    && (v.processReaped === undefined || typeof v.processReaped === 'boolean')
    && (v.outputArchived === undefined || typeof v.outputArchived === 'boolean')
    && (native === undefined || object(native) && Object.keys(native).length === 2
      && typeof native.domain === 'string' && ['errno', 'win32', 'hresult'].includes(native.domain) && typeof native.code === 'number'
      && Number.isInteger(native.code) && native.code >= -2147483648 && native.code <= 2147483647);
}
function waitedForProgram(sandbox: SandboxDiagnostic, backend: string): boolean {
  return sandbox.v === 1 && sandbox.selectedBackend === backend && sandbox.actualBackend === backend
    && sandbox.phase === 'run' && sandbox.operation === 'wait' && sandbox.commandStarted === 'unknown' && sandbox.processReaped === true;
}
export function windowsProgramReport(sandbox: SandboxDiagnostic | undefined): 'windows_git_cwd_reported' | 'windows_git_tag_lock_reported' | 'windows_msys_init_reported' | undefined {
  if (!sandbox || !(waitedForProgram(sandbox, 'windows-lpac') || waitedForProgram(sandbox, 'windows-mxc'))) return;
  if (sandbox.reasonCode === 'windows_git_cwd_reported' || sandbox.reasonCode === 'windows_git_tag_lock_reported' || sandbox.reasonCode === 'windows_msys_init_reported') return sandbox.reasonCode;
}
/** The v1 reason refines a nonzero exit; it is not a new phase, native OS error,
 * proof of script entry, or a request to broaden policy. Older v1 readers can
 * retain all original fields and ignore an unfamiliar reason identifier. */
export function sandboxProgramReport(sandbox: SandboxDiagnostic | undefined, source: { toolName?: string; status: string; errorCode?: string }, exitCode: unknown) {
  if (sandbox?.reasonCode === 'macos_git_tag_lock_reported' && waitedForProgram(sandbox, 'sandbox-exec')
    && source.toolName === 'bash' && source.status === 'failed' && source.errorCode === 'bash_exit_nonzero' && exitCode === 128) return sandbox.reasonCode;
  return windowsProgramReport(sandbox);
}
export function sandboxDiagnosticFromOutput(output: unknown): SandboxDiagnostic | undefined {
  const value = object(output) && object(output.details) ? output.details.sandbox : undefined;
  return isSandboxDiagnostic(value) ? value : undefined;
}
