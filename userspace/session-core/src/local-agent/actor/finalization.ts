import type { AgentComposition } from '../plugins.js';
import { readHostShellReceipt, type ManagedProcessSnapshot, type NewSessionEvent, type RunSettlement, type ToolExecutionRecord } from '@achbit/protocol';
import { type LoopSnapshot, pendingToolRequests, terminalToolEvents } from '../loop.js';
import { assertToolRecordIdentity, expectedToolRecordIdentity } from '../loopTools.js';
import { isRecord } from '../loopFacts.js';
import { managedJobFromRecord } from '../modelToolResult.js';
import { errorFact } from '../loopFailure.js';
import { terminalCapacityEvents } from '../agentCapacity.js';


interface FinalizationPort {
  sessionId: string;
  kernel: AgentComposition['kernel'];
  closeProcesses?: () => Promise<void>;
  cancelAgents(): Promise<void>;
  releaseRun: AgentComposition['runPreparation']['release'];
  appendLifecycleEvents(events: readonly NewSessionEvent[]): Promise<void>;
  loadSnapshot(): Promise<LoopSnapshot>;
}

function matchesProcessRecord(record: ToolExecutionRecord, expected: ReturnType<typeof expectedToolRecordIdentity>): boolean {
  const effect = record.preparedEffect;
  if (record.outcome !== 'completed' || effect.origin !== 'coreBuiltin' || effect.providerRef !== 'achbit:processes') return false;
  assertToolRecordIdentity(record, expected);
  assertToolRecordIdentity({ ...effect, input: record.input }, expected);
  return true;
}

// A Host may persist a wait result after Session loses the feed. Persist the
// process fact before release and reuse the verified wait for tool settlement.
async function recoverWaitTerminals(
  kernel: FinalizationPort['kernel'], snapshot: LoopSnapshot, runId: string, missing: ManagedProcessSnapshot[],
) {
  const terminals: ManagedProcessSnapshot[] = [];
  const waits = new Map<string, ToolExecutionRecord>();
  for (const request of pendingToolRequests(snapshot.events, runId)) {
    const { toolName, input } = request.payload;
    if (toolName !== 'process' || input.action !== 'wait') continue;
    const active = missing.find(job => job.jobId === input.jobId);
    if (!active?.attemptId || terminals.some(job => job.jobId === active.jobId)) continue;
    const wait = await kernel.readRecord(request.callId);
    if (!wait || !matchesProcessRecord(wait, expectedToolRecordIdentity(snapshot, request))
      || wait.preparedEffect.operation !== 'process' || wait.outcome !== 'completed'
      || !isRecord(wait.output) || !isRecord(wait.output.wait) || wait.output.wait.jobId !== active.jobId) continue;
    const job = managedJobFromRecord(wait);
    if (!job || job.status !== 'completed' || job.revision <= active.revision || job.jobId !== active.jobId
      || job.sessionId !== snapshot.state.sessionId || job.runId !== runId || job.callId !== active.callId
      || job.attemptId !== active.attemptId || job.startedAt !== active.startedAt || job.toolName !== active.toolName) continue;
    const launch = snapshot.events.find(event => event.type === 'tool.requested' && event.runId === runId && event.callId === job.callId);
    const completed = snapshot.events.find(event => event.type === 'tool.completed' && event.runId === runId && event.callId === job.callId);
    if (launch?.type !== 'tool.requested' || completed?.type !== 'tool.completed'
      || launch.payload.toolName !== 'process' || launch.payload.input.action !== 'start'
      || launch.payload.attemptId !== job.attemptId || completed.sequence >= request.sequence) continue;
    const start = completed.payload.record;
    if (!matchesProcessRecord(start, expectedToolRecordIdentity(snapshot, launch))
      || start.preparedEffect.operation !== job.toolName || start.preparedEffect.processExecutionScope !== 'host') continue;
    const original = managedJobFromRecord(start);
    if (!original || original.status !== 'active' || original.revision > active.revision
      || original.jobId !== job.jobId || original.sessionId !== job.sessionId || original.runId !== job.runId
      || original.callId !== job.callId || original.attemptId !== job.attemptId || original.startedAt !== job.startedAt
      || original.toolName !== job.toolName) continue;
    const receipt = readHostShellReceipt(job, job.result);
    if (receipt?.processReaped && receipt.outputArchived && receipt.tempCleanup === 'removed') {
      terminals.push(job);
      waits.set(request.callId, wait);
    }
  }
  return { terminals, waits };
}

async function appendProcessTerminals(port: FinalizationPort, runId: string, jobs: ManagedProcessSnapshot[]): Promise<void> {
  if (jobs.length) await port.appendLifecycleEvents(jobs.map(job => ({
    type: 'process.updated', sessionId: port.sessionId, runId, callId: job.callId, payload: { job },
  })));
}

export async function finalizeRun(
  port: FinalizationPort,
  snapshot: LoopSnapshot,
  runId: string,
  settlement: RunSettlement,
): Promise<boolean> {
  const runtime = snapshot.state.runRuntimeSnapshots[runId];
  if (!runtime) throw new Error('run_runtime_snapshot_missing');
  let verifiedWaits: ReadonlyMap<string, ToolExecutionRecord> | undefined;
  if (!snapshot.state.runRuntimeReleases[runId]) {
    let released;
    try {
      // The feed must durably capture its final snapshots BEFORE Kernel release discards
      // the job registry. A failed read is a retriable release failure, not a settled run.
      if (port.closeProcesses) await port.closeProcesses();
      else {
        const owned = Object.values(snapshot.state.processes).filter(job => job.runId === runId && job.status === 'active');
        if (owned.length) {
          const revisions = Object.fromEntries(owned.map(job => [job.jobId, job.revision]));
          const jobs = await port.kernel.readProcesses({ sessionId: port.sessionId, runId, revisions, cancel: true });
          const changed = jobs.filter(job => owned.some(old => old.jobId === job.jobId && old.callId === job.callId
            && old.attemptId === job.attemptId && job.revision > old.revision) && job.status !== 'active');
          // Keep live receipts durable even if a separate archived wait cannot be read.
          await appendProcessTerminals(port, runId, changed);
          const missing = owned.filter(old => !jobs.some(job => job.jobId === old.jobId));
          if (missing.length) {
            const recovered = await recoverWaitTerminals(port.kernel, snapshot, runId, missing);
            await appendProcessTerminals(port, runId, recovered.terminals);
            verifiedWaits = recovered.waits;
          }
        }
      }
      snapshot = await port.loadSnapshot();
      if (Object.values(snapshot.state.processes).some(job => job.runId === runId && job.status === 'active')) {
        throw new Error('managed_process_cleanup_unconfirmed');
      }
      const cleanup = await Promise.allSettled([
        port.cancelAgents(),
        port.releaseRun({ sessionId: port.sessionId, runId,
          kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef }),
      ]);
      const errors = cleanup.flatMap(result => result.status === 'rejected' ? [result.reason] : []);
      if (errors.length) throw new AggregateError(errors, 'run_runtime_cleanup_failed');
      const ownRelease = cleanup[1]!;
      if (ownRelease.status !== 'fulfilled') throw new Error('run_runtime_release_missing');
      released = ownRelease.value;
    } catch (error) {
      await port.appendLifecycleEvents([{
        type: 'run.runtime.release_failed',
        sessionId: port.sessionId,
        runId,
        payload: {
          runRuntimeSnapshotRef: runtime.runRuntimeSnapshotRef,
          extensionGenerationRef: runtime.extensionGenerationRef,
          kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef,
          providerRuntimeRef: runtime.provider.providerRuntimeRef,
          error: errorFact(error),
        },
      }]);
      return false;
    }
    // Persist the small release receipt before gathering/writing tool results.
    // A later journal failure must not erase the physical cleanup acknowledgement.
    await port.appendLifecycleEvents([
      {
        type: 'run.runtime.released',
        sessionId: port.sessionId,
        runId,
        payload: {
          runRuntimeSnapshotRef: runtime.runRuntimeSnapshotRef,
          extensionGenerationRef: runtime.extensionGenerationRef,
          kernelCatalogSnapshotRef: released.kernelCatalogSnapshotRef,
          providerRuntimeRef: runtime.provider.providerRuntimeRef,
          pluginInstanceRefs: (snapshot.state.runToolViews[runId] ?? runtime).selectedPlugins.plugins.map((plugin) => (
            plugin.pluginInstanceRef
          )),
          alreadyReleased: released.alreadyReleased,
          ...(released.recoveredAfterRestart ? { recoveredAfterRestart: true as const } : {}),
        },
      },
    ]);
    snapshot = await port.loadSnapshot();
  }
  const tools = await terminalToolEvents(
    snapshot, runId, port.kernel, settlement, verifiedWaits,
  );
  await port.appendLifecycleEvents([
    ...tools, ...terminalCapacityEvents(snapshot.events, runId, settlement),
    {
      type: 'run.settled',
      sessionId: port.sessionId,
      runId,
      payload: structuredClone(settlement),
    },
  ]);
  return true;
}
