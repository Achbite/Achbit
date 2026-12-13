import { workspaceBinding, fakeRunPreparation, completedExecutionReply } from '../local-agent-fixtures.mjs';


export const shell = { toolBindingRef: 'binding:shell', name: 'bash', description: 'Run a command', origin: 'coreBuiltin',
  availability: 'callable', possibleEffects: ['process'], inputSchema: { type: 'object', required: ['command'], properties: { command: { type: 'string' } } } };
export const context = { workspaceId: workspaceBinding.workspaceId, workspaceRoot: '/workspace', command: 'make check',
  cwd: '/workspace', environment: { shell: '/bin/bash', executionScope: 'host' }, terminal: null, workspaceMode: 'write', toolName: 'bash' };

export function reviewerPreparation(options) {
  const preparation = fakeRunPreparation(options);
  const prepare = preparation.port.prepare;
  preparation.port.prepare = async request => {
    const prepared = await prepare(request);
    prepared.runtimeSnapshot.approvalReviewer = { ...prepared.runtimeSnapshot.provider,
      providerRuntimeRef: 'provider-runtime:reviewer', profileId: 'profile:reviewer',
      contextWindowTokens: 8192, maxOutputTokens: 1024, hostedWebSearch: 'none' };
    return prepared;
  };
  return preparation;
}

export function shellReply(request) {
  const reply = completedExecutionReply(request, { workspaceId: workspaceBinding.workspaceId, command: request.input.command,
    cwd: '.', workspaceMode: 'write', executionScope: 'host', terminal: false, stdout: 'Passed', stderr: '', exitCode: 0,
    success: true, timedOut: false, truncated: false, capturedBytes: 6, durationMs: 1,
    environment: { shell: '/bin/bash', interactive: false, executionScope: 'host', terminal: false,
      pathSource: 'preparedRunEnvironment', writeScope: 'hostUser', homeWritable: true, networkAccess: true } });
  reply.record.preparedEffect.logicalTargets = ['.'];
  Object.assign(reply.record.preparedEffect.canonicalInvocation.arguments, { workspaceMode: 'write', executionScope: 'host' });
  reply.record.preparedEffect.processWorkspaceMode = 'write'; reply.record.preparedEffect.processExecutionScope = 'host';
  return reply;
}
