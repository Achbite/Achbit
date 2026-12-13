import type { AgentComposition } from '../plugins.js';
import type { NewSessionEvent, RunSettlement } from '@achbit/protocol';
import { type LoopSnapshot, terminalToolEvents } from '../loop.js';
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

export async function finalizeRun(
  port: FinalizationPort,
  snapshot: LoopSnapshot,
  runId: string,
  settlement: RunSettlement,
): Promise<boolean> {
  const runtime = snapshot.state.runRuntimeSnapshots[runId];
  if (!runtime) throw new Error('run_runtime_snapshot_missing');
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
          if (changed.length) await port.appendLifecycleEvents(changed.map(job => ({ type:'process.updated', sessionId:port.sessionId,
            runId, callId:job.callId, payload:{job} })));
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
    snapshot, runId, port.kernel, settlement,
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
