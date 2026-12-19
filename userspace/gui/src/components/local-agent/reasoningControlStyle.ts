import { DEFAULT_USER_SETTINGS } from '@achbit/protocol';

export const REASONING_CONTROL_SETTING = 'gui.reasoningEffortControl';
export type ReasoningControlStyle = 'segments' | 'slider';

export function reasoningControlStyle(value: unknown): ReasoningControlStyle {
  value ??= DEFAULT_USER_SETTINGS[REASONING_CONTROL_SETTING];
  if (value === 'segments' || value === 'slider') return value;
  throw new Error(`invalid_reasoning_effort_control:${String(value)}`);
}
