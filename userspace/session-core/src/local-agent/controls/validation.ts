import type { ToolInputIssue } from '@achbit/protocol';


export function normalizedTarget(value: unknown): string {
  const target = requiredText(value, 'target');
  const segments = target.split('/');
  if (
    target.trim() !== target
    || target.startsWith('/')
    || target.includes('\\')
    || target.includes('\0')
    || segments.some((segment) => !segment || segment === '.' || segment === '..')
  ) {
    throw new SessionControlError(
      'session_control_plan_target_invalid',
      'A plan target must be an unambiguous normalized workspace-relative path.',
    );
  }
  return target;
}

export function requiredText(value: unknown, field: string): string {
  if (typeof value !== 'string' || !value.trim() || value.length > 2_000_000) {
    throw new SessionControlError(
      'session_control_field_invalid',
      `Session control field ${field} must be a nonempty string.`,
    );
  }
  return value;
}

export function requiredIdentifier(value: unknown, field: string, maxLength?: number): string {
  const id = requiredText(value, field);
  if (maxLength !== undefined && id.length > maxLength || !/^[A-Za-z0-9][A-Za-z0-9._:-]*$/u.test(id)) {
    throw new SessionControlError(
      'session_control_identifier_invalid',
      `Invalid identifier in session control field ${field}.`,
    );
  }
  return id;
}

export function requiredDisplayText(value: unknown, field: string, maxLength: number): string {
  const text = requiredText(value, field);
  if (
    text.trim() !== text
    || [...text].length > maxLength
    || [...text].some((character) => /[\u0000-\u001f\u007f]/u.test(character))
  ) {
    throw new SessionControlError(
      'session_control_display_text_invalid',
      `Session control field ${field} must be a single-line title of at most ${maxLength} characters without surrounding whitespace, line breaks or control characters. Use summary/details for paragraphs.`,
    );
  }
  return text;
}

export function assertExactKeys(
  value: Record<string, unknown>,
  allowed: readonly string[],
  optional: readonly string[] = [],
  location = 'call',
): void {
  const allowedSet = new Set(allowed);
  const optionalSet = new Set(optional);
  const unexpected = Object.keys(value).filter((key) => !allowedSet.has(key));
  const missing = allowed.filter((key) => !optionalSet.has(key) && value[key] === undefined);
  if (unexpected.length || missing.length) {
    const wireField = (key: string) => key === 'workspaceId' ? 'workspace' : key;
    const details = [
      ...(unexpected.length ? [`Unsupported fields: ${unexpected.map(wireField).join(', ')}`] : []),
      ...(missing.length ? [`Missing fields: ${missing.map(wireField).join(', ')}`] : []),
    ].join('. ');
    throw new SessionControlError(
      'session_control_shape_invalid',
      `Session control ${location} fields do not match the current schema: ${details}. Allowed fields: ${allowed.map(wireField).join(', ')}.`,
      // agent/session operations have an exact top-level field contract. Other
      // validators retain their own location (including nested Plan fields).
      allowed.includes('action') ? [
        ...unexpected.map(key => ({ path: `$.${wireField(key)}`, rule: 'additionalProperties', message: `Unsupported field: ${wireField(key)}.` })),
        ...missing.map(key => ({ path: `$.${wireField(key)}`, rule: 'required', message: `Missing field: ${wireField(key)}.` })),
      ] : undefined,
    );
  }
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

export class SessionControlError extends Error {
  readonly issues: ToolInputIssue[];
  constructor(readonly code: string, message: string, field: string | ToolInputIssue[] = '$') {
    super(message);
    this.name = 'SessionControlError';
    this.issues = typeof field === 'string' ? [{ path: field, rule: code, message }] : field;
  }
}
