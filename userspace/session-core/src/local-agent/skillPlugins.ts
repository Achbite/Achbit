import { permissionSettings, validatePermissionPatches } from '@achbit/protocol';
import type { UserSettings, RunRuntimeSnapshot } from '@achbit/protocol';

/** The prepared view owns the location. Only the current request can name a reader. */
export function mountedSkillEntries(
  plugins: RunRuntimeSnapshot['selectedPlugins']['plugins'], tools: RunRuntimeSnapshot['tools'], readTool?: string,
) {
  if (!plugins.length) return [];
  const callable = (name: string) => tools.some(tool => tool.origin === 'coreBuiltin' && tool.availability === 'callable' && tool.name === name);
  const fileReader = callable('fs.read');
  if (!fileReader && !callable('bash') && !callable('powershell')) return [];
  return plugins.flatMap(({ uri, skillEntryPath: path }) => path
    ? [{ uri, path, ...(fileReader && readTool ? { readTool } : {}) }] : []);
}

export type InstructionContribution = RunRuntimeSnapshot['instructions'][number];

export interface RunPluginConfig {
  extensionGenerationRef: string;
  permissions: UserSettings;
  selectedPlugins: readonly {
    uri: string;
    displayName: string;
    capabilitySummary: string;
  }[];
}

export function decodeRunPluginConfig(value: unknown): RunPluginConfig {
  if (
    !isRecord(value)
    || !hasExactKeys(value, [
      'extensionGenerationRef',
      'permissions',
      'selectedPlugins',
    ])
    || !isIdentifier(value.extensionGenerationRef)
    || !Array.isArray(value.selectedPlugins)
  ) {
    throw new Error('run_plugin_config_invalid');
  }
  validatePermissionPatches(value.permissions);
  const seen = new Set<string>();
  const selectedPlugins = value.selectedPlugins.map((item) => {
    if (
      !isRecord(item)
      || !hasExactKeys(item, ['uri', 'displayName', 'capabilitySummary'])
      || typeof item.uri !== 'string'
      || !/^plugin:\/\/[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$/u.test(item.uri)
      || seen.has(item.uri)
      || typeof item.displayName !== 'string'
      || !item.displayName.trim()
      || item.displayName.length > 160
      || typeof item.capabilitySummary !== 'string'
      || !item.capabilitySummary.trim()
    ) {
      throw new Error('run_selected_plugin_config_invalid');
    }
    seen.add(item.uri);
    return {
      uri: item.uri,
      displayName: item.displayName,
      capabilitySummary: item.capabilitySummary,
    };
  });
  return {
    extensionGenerationRef: value.extensionGenerationRef,
    permissions: permissionSettings(value.permissions),
    selectedPlugins,
  };
}

export function runtimeInstructions(instructions: readonly InstructionContribution[]): readonly InstructionContribution[] {
  const seen = new Set<string>();
  for (const instruction of instructions) {
    if (!isIdentifier(instruction.id) || !instruction.text.trim() || seen.has(instruction.id)) {
      throw new Error('run_instruction_invalid');
    }
    seen.add(instruction.id);
  }
  return Object.freeze([...instructions]
    .sort((left, right) => left.id.localeCompare(right.id, 'en'))
    .map((instruction) => Object.freeze({ ...instruction })));
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

function hasExactKeys(value: Record<string, unknown>, keys: readonly string[]): boolean {
  return Object.keys(value).length === keys.length
    && Object.keys(value).every((key) => keys.includes(key));
}

function isIdentifier(value: unknown): value is string {
  return typeof value === 'string'
    && Boolean(value)
    && value.trim() === value
    && /^[A-Za-z0-9][A-Za-z0-9_.:@/-]*$/u.test(value);
}
