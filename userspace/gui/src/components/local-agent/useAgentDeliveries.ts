import { useEffect, useRef, useState } from 'react';
import type { ArtifactProjection, SessionProjection } from '@achbit/protocol';
import { readTranscriptOverview } from '../../services/localAgentApi';
import { useLocalAgentStore } from '../../state/localAgentStore';

export async function childDeliveries(root: SessionProjection, roots: readonly string[], signal: AbortSignal,
  read = readTranscriptOverview, activeMembers?: Set<string>, refresh?: () => void): Promise<ArtifactProjection[]> {
  signal.throwIfAborted();
  const index = useLocalAgentStore.getState().childOutputs;
  const held = index.get(root, activeMembers);
  if (held) return held;
  // A grandchild can publish during the first read, before its identity is known to the rail.
  const changes = new Set<string | null>();
  const stop = index.subscribe(id => { changes.add(id); });
  try {
    const summary = await read(root.sessionId, signal);
    signal.throwIfAborted();
    const artifacts = summary.childDeliverables;
    const visited = new Set([...roots, ...summary.memberIds]);
    visited.delete(root.sessionId);
    const missedChange = [...visited].some(id => changes.has(id) && !activeMembers?.has(id));
    if (activeMembers) {
      activeMembers.clear();
      for (const id of visited) activeMembers.add(id);
    }
    index.save(root, visited, artifacts, changes);
    if (missedChange) refresh?.();
    return artifacts;
  } finally { stop(); }
}

interface DeliveryResult { sessionId?: string; artifacts: ArtifactProjection[]; error?: string }

export function useAgentDeliveries(projection: SessionProjection | null) {
  const sessionId = projection?.sessionId;
  const tasks = new Map(projection?.agentTasks?.map(task => [task.agentSessionId, task]));
  const children = (projection?.agentChildren ?? []).filter(child => tasks.get(child.agentSessionId)?.childRunId);
  const signature = JSON.stringify(children.map(({ agentSessionId: id }) => [id, tasks.get(id)?.childRunId, tasks.get(id)?.status]));
  const hasChildren = children.length > 0;
  const settledParent = projection?.run?.status === 'completed' ? projection : null;
  const index = useLocalAgentStore(state => state.childOutputs);
  const [result, setResult] = useState<DeliveryResult>({ artifacts: [] });
  const update = useRef<((parent: SessionProjection, roots: string[]) => void) | null>(null);

  useEffect(() => {
    if (!sessionId || !hasChildren) { setResult({ sessionId, artifacts: [] }); return; }
    const controller = new AbortController();
    const { signal } = controller;
    let target: { parent: SessionProjection; roots: string[]; members: Set<string> };
    let reading = false, dirty = false;
    // Aborting a fetch does not withdraw work already running on the Host.
    // Keep one read per rail and fold changes during that read into one follow-up.
    async function refresh() {
      if (signal.aborted) return;
      dirty = true;
      if (reading) return;
      reading = true;
      while (dirty && !signal.aborted) {
        dirty = false;
        const { parent, roots, members } = target;
        try {
          const artifacts = await childDeliveries(parent, roots, signal, readTranscriptOverview, members, refresh);
          if (!dirty && !signal.aborted) setResult({ sessionId, artifacts });
        } catch (error) {
          if (!dirty && !signal.aborted) setResult({ sessionId, artifacts: [], error: error instanceof Error ? error.message : String(error) });
        }
      }
      reading = false;
    }
    update.current = (parent, roots) => {
      target = { parent, roots, members: new Set(roots) };
      void refresh();
    };
    const stop = index.subscribe(id => {
      if (id === null ? index.connected : target.members.has(id)) void refresh();
    });
    return () => { update.current = null; stop(); controller.abort(); };
  }, [index, sessionId, hasChildren]);

  useEffect(() => {
    if (projection) update.current?.(projection, children.map(child => child.agentSessionId));
  }, [index, sessionId, signature, settledParent]);

  const held = projection && index.get(projection);
  if (held) return { sessionId, artifacts: held, error: undefined };
  return result.sessionId === sessionId ? result : { artifacts: [] };
}
