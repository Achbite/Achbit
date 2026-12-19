export const PROJECT_ENVIRONMENTS = 'agent.projectEnvironments';

const shells = ['auto', 'powershell7', 'windowsPowerShell', 'gitBash'] as const;
export type ProjectEnvironment =
  | { kind: 'native'; shell?: typeof shells[number]; gitBashPath?: string }
  | { kind: 'wsl'; distribution: string; worker: string };

function isEnvironment(value: unknown): value is ProjectEnvironment {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  const target = value as Record<string, unknown>;
  if (target.kind === 'wsl') {
    return typeof target.distribution === 'string' && typeof target.worker === 'string';
  }
  return target.kind === 'native'
    && (target.shell === undefined || shells.some(shell => shell === target.shell))
    && (target.gitBashPath === undefined || typeof target.gitBashPath === 'string');
}

// Verify what the editor reads. The Kernel validates the full map on every write.
export function readProjectEnvironments(raw: unknown):
  | { valid: true; projects: Record<string, ProjectEnvironment>; legacy: boolean }
  | { valid: false; detail?: string } {
  try {
    const value: unknown = raw === undefined ? {} : typeof raw === 'string' ? JSON.parse(raw) : raw;
    if (!value || typeof value !== 'object' || Array.isArray(value) || !Object.values(value).every(isEnvironment)) {
      return { valid: false };
    }
    return { valid: true, projects: value as Record<string, ProjectEnvironment>, legacy: typeof raw === 'object' };
  } catch (reason) {
    return { valid: false, detail: String(reason) };
  }
}
