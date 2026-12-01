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
  reasonCode?: string;
  nativeError?: { domain: 'errno' | 'win32' | 'hresult'; code: number };
  processReaped?: boolean;
  outputArchived?: boolean;
  tempCleanup?: 'removed' | 'failed';
}
const object = (v: unknown): v is Record<string, unknown> => !!v && typeof v === 'object' && !Array.isArray(v);
const identifier = (v: unknown): v is string => typeof v === 'string' && /^[a-zA-Z0-9_-]{1,96}$/u.test(v);
const keys = new Set(['v', 'selectedBackend', 'actualBackend', 'phase', 'operation', 'commandStarted', 'networkGranted', 'reasonCode', 'nativeError', 'processReaped', 'outputArchived', 'tempCleanup']);
export function isSandboxDiagnostic(v: unknown): v is SandboxDiagnostic {
  if (!object(v) || v.v !== 1 || !Object.keys(v).every(k => keys.has(k))) return false;
  const native = v.nativeError;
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
export function sandboxDiagnosticFromOutput(output: unknown): SandboxDiagnostic | undefined {
  const value = object(output) && object(output.details) ? output.details.sandbox : undefined;
  return isSandboxDiagnostic(value) ? value : undefined;
}
