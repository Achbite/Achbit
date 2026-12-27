export function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

export function isExactRecord(value: unknown, keys: readonly string[], optional: readonly string[] = []): value is Record<string, unknown> {
  return isRecord(value) && hasExactKeys(value, keys, optional);
}

export function hasExactKeys(value: Record<string, unknown>, keys: readonly string[], optional: readonly string[] = []): boolean {
  return keys.every((key) => Object.hasOwn(value, key))
    && Object.keys(value).every((key) => keys.includes(key) || optional.includes(key));
}

export function isNonEmptyText(value: unknown): value is string {
  return typeof value === 'string' && Boolean(value.trim());
}

/** Matches Host character counts without modifying or normalizing the submitted name. */
export function validDisplayName(value: unknown, limit: number): value is string {
  return isNonEmptyText(value) && (value.length <= limit || value.length <= limit * 2 && [...value].length <= limit)
    && !/[\p{Cc}\p{Cs}]/u.test(value);
}

export function isPositiveSafeInteger(value: unknown): value is number {
  return Number.isSafeInteger(value) && Number(value) > 0;
}
