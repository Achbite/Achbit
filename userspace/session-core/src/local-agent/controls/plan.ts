import type { JsonObject, PlanOperation, ExecutionPlanStep } from '@achbit/protocol';
import type { PlanPublicationDraft, PlanScopeExtension } from './contracts.js';
import {
  assertExactKeys, requiredText, SessionControlError, requiredDisplayText, isRecord,
  requiredIdentifier, normalizedTarget,
} from './validation.js';


const PLAN_OPERATION_SCHEMA: JsonObject = {
  oneOf: [
    {
      type: 'object',
      additionalProperties: false,
      required: ['workspace', 'operation', 'target'],
      properties: {
        workspace: { type: 'string', minLength: 1 },
        operation: {
          type: 'string',
          enum: ['fs.write', 'fs.edit', 'document.render', 'browser.capture'],
        },
        target: { type: 'string', minLength: 1 },
        targetKind: { type: 'string', enum: ['file', 'directoryTree'], description: 'Omit or use file for one file. directoryTree explicitly permits creating and editing descendant files; it does not permit deletion.' },
      },
    },
    {
      type: 'object',
      additionalProperties: false,
      required: ['workspace', 'operation', 'target', 'targetKind'],
      properties: {
        workspace: { type: 'string', minLength: 1 },
        operation: { type: 'string', enum: ['fs.delete'] },
        target: { type: 'string', minLength: 1 },
        targetKind: { type: 'string', enum: ['file', 'directoryTree'] },
      },
    },
    {
      type: 'object',
      additionalProperties: false,
      required: ['workspace', 'operation', 'writablePaths'],
      properties: {
        workspace: { type: 'string', minLength: 1 },
        operation: { type: 'string', enum: ['bash', 'powershell'] },
        command: { type: 'string', minLength: 1, maxLength: 16_384 },
        writablePaths: {
          type: 'array',
          description: 'Normalized workspace-relative directories this command may write. Use [] when no project writes are needed. The workspace root (.) is not a write target.',
          items: { type: 'object', additionalProperties: false, required: ['path', 'kind'], properties: {
            path: { type: 'string', minLength: 1 }, kind: { type: 'string', enum: ['directory'] },
          } },
        },
        terminal: {
          type: 'object',
          additionalProperties: false,
          required: ['stdin'],
          properties: {
            stdin: { type: 'string', maxLength: 65_536 },
          },
        },
      },
    },
  ],
};

const PLAN_TITLE_SCHEMA: JsonObject = {
  type: 'string', minLength: 1, maxLength: 240,
  pattern: '^[^\\s\\u0000-\\u001f\\u007f](?:[^\\u0000-\\u001f\\u007f]*[^\\s\\u0000-\\u001f\\u007f])?$(?![\\s\\S])',
  description: 'Single-line inline Markdown title, at most 240 characters. No leading/trailing whitespace, line breaks or control characters. Put paragraphs in summary/details.',
};

export const PLAN_SCHEMA: JsonObject = {
  type: 'object',
  additionalProperties: false,
  required: ['summary', 'mutationManifest'],
  anyOf: [{ required: ['title', 'steps'] }, { required: ['mode'] }],
  properties: {
    mode: { type: 'string', enum: ['extendScope'], description: 'Add scope to the current confirmed Plan using summary (reason) and mutationManifest (additions); omit title and steps. Existing phases and verification are preserved.' },
    title: PLAN_TITLE_SCHEMA,
    summary: { type: 'string', minLength: 1, description: 'Markdown prose. Use actual paragraph breaks, not literal backslash-n text.' },
    steps: {
      type: 'array',
      minItems: 1,
      items: {
        type: 'object',
        additionalProperties: false,
        required: ['stepId', 'title', 'details'],
        properties: {
          stepId: { type: 'string', minLength: 1 },
          title: PLAN_TITLE_SCHEMA,
          details: { type: 'string', minLength: 1 },
          verification: {
            type: 'array',
            items: { type: 'string', minLength: 1 },
          },
        },
      },
    },
    mutationManifest: {
      type: 'array',
      items: PLAN_OPERATION_SCHEMA,
    },
  },
};

export function decodePlan(value: Record<string, unknown>): PlanPublicationDraft | PlanScopeExtension {
  if (value.mode === 'extendScope') {
    assertExactKeys(value, ['mode', 'summary', 'mutationManifest'], [], 'plan scope extension');
    return { mode: 'extendScope', summary: requiredText(value.summary, 'summary'), mutationManifest: decodeManifest(value.mutationManifest) };
  }
  assertExactKeys(value, ['title', 'summary', 'steps', 'mutationManifest'], [], 'plan');
  if (!Array.isArray(value.steps) || value.steps.length < 1) {
    throw new SessionControlError(
      'session_control_plan_steps_invalid',
      'plan.publish requires at least one step.',
    );
  }
  const stepIds = new Set<string>();
  const title = requiredDisplayText(value.title, 'title', 240);
  const summary = requiredText(value.summary, 'summary');
  const steps = value.steps.map((candidate, index) => decodePlanStep(candidate, stepIds, index));
  return { title, summary, steps, mutationManifest: decodeManifest(value.mutationManifest) };
}

function decodeManifest(value: unknown): PlanOperation[] {
  if (!Array.isArray(value)) {
    throw new SessionControlError('session_control_plan_manifest_invalid', 'plan.publish mutationManifest must be an array.');
  }
  const mutationManifest: PlanOperation[] = [];
  const shapeErrors: string[] = [];
  for (const [index, candidate] of value.entries()) {
    try { mutationManifest.push(decodePlanOperation(candidate, index)); }
    catch (error) {
      if (!(error instanceof SessionControlError) || error.code !== 'session_control_shape_invalid') throw error;
      shapeErrors.push(error.message);
    }
  }
  // Return every invalid manifest shape in the same correction result.
  // No partially decoded plan is published.
  if (shapeErrors.length) throw new SessionControlError('session_control_shape_invalid', shapeErrors.join('\n'));
  return mutationManifest;
}

function decodePlanStep(value: unknown, seen: Set<string>, index: number): ExecutionPlanStep {
  if (!isRecord(value)) {
    throw new SessionControlError('session_control_plan_step_invalid', 'Plan step must be an object.');
  }
  assertExactKeys(value, ['stepId', 'title', 'details', 'verification'], ['verification'], `steps[${index}]`);
  const stepId = requiredIdentifier(value.stepId, 'stepId');
  if (seen.has(stepId)) {
    throw new SessionControlError(
      'session_control_plan_step_duplicate',
      'Duplicate plan stepId.',
    );
  }
  seen.add(stepId);
  if (
    value.verification !== undefined
    && !Array.isArray(value.verification)
  ) {
    throw new SessionControlError(
      'session_control_plan_verification_invalid',
      'Plan step verification must be an array of strings.',
    );
  }
  return {
    stepId,
    title: requiredDisplayText(value.title, 'title', 240),
    details: requiredText(value.details, 'details'),
    ...(value.verification === undefined
      ? {}
      : {
          verification: value.verification.map((entry, index) => (
            requiredText(entry, `verification[${index}]`)
          )),
        }),
  };
}

function decodePlanOperation(value: unknown, index: number): PlanOperation {
  if (!isRecord(value)) {
    throw new SessionControlError(
      'session_control_plan_operation_invalid',
      'Plan operation must be an object.',
    );
  }
  const operation = value.operation;
  const workspaceId = requiredIdentifier(value.workspaceId, 'workspaceId');
  if (operation === 'bash' || operation === 'powershell') {
    assertExactKeys(
      value,
      ['workspaceId', 'operation', 'command', 'terminal', 'writablePaths'],
      ['command', 'terminal'],
      `mutationManifest[${index}]`,
    );
    const command = value.command === undefined ? undefined : requiredText(value.command, 'command');
    if (command !== undefined && command.length > 16_384) {
      throw new SessionControlError('session_control_plan_shell_invalid', 'Shell plan commands must not exceed 16384 characters.');
    }
    const terminal = value.terminal === undefined ? undefined : decodeTerminalInput(value.terminal);
    if (!Array.isArray(value.writablePaths)) {
      throw new SessionControlError('session_control_plan_shell_invalid', 'writablePaths must be a list of directories. Use [] for no project writes.');
    }
    const writablePaths = value.writablePaths.map((entry) => {
      if (!isRecord(entry) || entry.kind !== 'directory') {
        throw new SessionControlError('session_control_plan_shell_invalid', 'Each writablePaths entry requires path and kind=directory. Use file tools for edits to project files.');
      }
      assertExactKeys(entry, ['path', 'kind'], [], 'writablePaths');
      const path = normalizedTarget(entry.path);
      return { path, kind: 'directory' as const };
    });
    return {
      workspaceId, operation, writablePaths,
      ...(command === undefined ? {} : { command }),
      ...(terminal ? { terminal } : {}),
    };
  }

  const target = normalizedTarget(value.target);
  if (operation === 'fs.delete') {
    assertExactKeys(value, ['workspaceId', 'operation', 'target', 'targetKind'], [], `mutationManifest[${index}]`);
    if (value.targetKind !== 'file' && value.targetKind !== 'directoryTree') {
      throw new SessionControlError(
        'session_control_plan_target_kind_invalid',
        'fs.delete requires an explicit targetKind of file or directoryTree.',
      );
    }
    return { workspaceId, operation, target, targetKind: value.targetKind };
  }
  assertExactKeys(value, ['workspaceId', 'operation', 'target', 'targetKind'], ['targetKind'], `mutationManifest[${index}]`);
  if (value.targetKind !== undefined && value.targetKind !== 'file' && value.targetKind !== 'directoryTree') {
    throw new SessionControlError('session_control_plan_target_kind_invalid', 'Write targetKind must be file or directoryTree.');
  }
  if (!['fs.write', 'fs.edit', 'document.render', 'browser.capture'].includes(String(operation))) {
    throw new SessionControlError(
      'session_control_plan_operation_unknown',
      'Unsupported v2 plan operation.',
    );
  }
  return {
    workspaceId,
    operation: operation as Exclude<PlanOperation['operation'], 'fs.delete' | 'bash' | 'powershell'>,
    target,
    ...(value.targetKind === undefined ? {} : { targetKind: value.targetKind }),
  };
}

function decodeTerminalInput(value: unknown): { stdin: string } {
  if (!isRecord(value)) {
    throw new SessionControlError(
      'session_control_plan_shell_invalid',
      'Shell terminal must be an object.',
    );
  }
  assertExactKeys(value, ['stdin']);
  if (
    typeof value.stdin !== 'string'
    || new TextEncoder().encode(value.stdin).byteLength > 65_536
  ) {
    throw new SessionControlError(
      'session_control_plan_shell_invalid',
      'Shell terminal.stdin must be a string of at most 65536 bytes.',
    );
  }
  return { stdin: value.stdin };
}
