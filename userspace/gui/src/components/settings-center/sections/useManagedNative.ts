import type { PluginCatalogProjection } from '@achbit/protocol';
import { useEffect, useRef, useState } from 'react';
import {
  applyNativePlan, displayState, effectiveVersion, planNativeAction, readNativeOperation, readNativeStatus, registrations,
  type NativeAction, type NativeId, type NativeOperation, type NativePlan, type NativeRelease, type NativeStatus,
} from '../../../services/managedNative';
import { errorText } from '../../../ui-plugins/runtime';

type Transfer =
  | { phase: 'idle' }
  | { phase: 'checking' | 'applying' | 'refreshing'; id: NativeId }
  | { phase: 'confirm'; id: NativeId; plan: NativePlan }
  | { phase: 'tracking' | 'finished'; id: NativeId; operation: NativeOperation }
  | { phase: 'error'; message: string };

const active = (op: NativeOperation) => op.status === 'pending' || op.status === 'running';

export function useManagedNative(refreshInstalled: () => Promise<void>, published: PluginCatalogProjection) {
  const observed = useRef(published);
  const [marketRevision, setMarketRevision] = useState(0);
  const [host, setHost] = useState<NativeStatus | null>();
  const [transfer, setTransfer] = useState<Transfer>({ phase: 'idle' });
  const [refresh, setRefresh] = useState(0);
  const action = useRef<AbortController | null>(null);
  const reviewedPlan = useRef<NativePlan | null>(null);
  const opener = useRef<HTMLElement | null>(null);
  const refreshView = useRef(refreshInstalled);
  refreshView.current = refreshInstalled;

  function begin() {
    action.current?.abort();
    action.current = new AbortController();
    return action.current.signal;
  }

  function fail(signal: AbortSignal, reason: unknown) {
    if (!signal.aborted) setTransfer({ phase: 'error', message: errorText(reason) });
  }

  function showStatus(status: NativeStatus | null) {
    setHost(status);
    const plugins = registrations(status);
    const pending = plugins.find(plugin => plugin.operation && active(plugin.operation));
    if (pending?.operation) {
      reviewedPlan.current = null;
      setTransfer({ phase: 'tracking', id: pending.registrationId, operation: pending.operation });
    } else if (transfer.phase === 'finished' && !plugins.some(plugin =>
      plugin.registrationId === transfer.id && plugin.operation?.operationId === transfer.operation.operationId)) {
      setTransfer({ phase: 'idle' });
    }
  }

  async function reconcile(owner: string, id: NativeId, op: NativeOperation, signal: AbortSignal) {
    if (signal.aborted) return;
    if (active(op)) {
      setTransfer({ phase: 'tracking', id, operation: op });
      return;
    }
    setTransfer({ phase: 'refreshing', id });
    const next = await readNativeStatus(signal);
    if (signal.aborted) return;
    const entry = registrations(next).find(plugin => plugin.registrationId === id);
    if (!next || next.target !== owner || !entry) throw new Error('Native plugin Host or registration changed');
    setHost(next);
    await refreshView.current();
    if (signal.aborted) return;
    const plan = reviewedPlan.current;
    if (op.status === 'succeeded' && (entry.operation?.operationId !== op.operationId ||
      (plan?.version && plan.version !== effectiveVersion(entry)) ||
      (op.action === 'enable' && !entry.enabled) || (op.action === 'disable' && entry.enabled) ||
      (op.action === 'restore' && displayState(entry) !== 'bundled') ||
      (op.action === 'remove' && entry.state !== 'removed') ||
      (['install', 'update', 'repair', 'rollback'].includes(op.action) && entry.state !== 'installed'))) {
      throw new Error('Native plugin changed after this operation. Refresh before continuing.');
    }
    setTransfer({ phase: 'finished', id, operation: op });
  }

  // UiPluginsProvider already consumes /user-settings/events and refreshes
  // the shared catalog. Coalesce notifications behind an open plan or job.
  const canRefresh = ['idle', 'finished', 'error'].includes(transfer.phase);
  useEffect(() => {
    if (!canRefresh || observed.current === published) return;
    const signal = begin();
    void readNativeStatus(signal).then(status => {
      if (signal.aborted) return;
      observed.current = published;
      showStatus(status);
      setMarketRevision(value => value + 1);
    }).catch(error => fail(signal, error));
  }, [published, canRefresh]);

  useEffect(() => {
    const signal = begin();
    setTransfer({ phase: 'idle' });
    reviewedPlan.current = null;
    setHost(undefined);
    void readNativeStatus(signal).then(status => {
      if (!signal.aborted) showStatus(status);
    }).catch(error => fail(signal, error));
    return () => action.current?.abort();
  }, [refresh]);

  useEffect(() => {
    if (transfer.phase !== 'tracking' || !host) return;
    const signal = action.current!.signal;
    const timer = setTimeout(() => {
      void readNativeOperation(transfer.operation.operationId, signal)
        .then(op => reconcile(host.target, transfer.id, op, signal))
        .catch(error => fail(signal, error));
    }, 650);
    return () => clearTimeout(timer);
  }, [transfer, host]);

  function review(button: HTMLElement, id: NativeId, change: NativeAction, release?: NativeRelease) {
    if (!host || !canRefresh) return;
    opener.current = button;
    const signal = begin();
    setTransfer({ phase: 'checking', id });
    void planNativeAction(host, id, change, signal, release).then(plan => {
      if (!signal.aborted) setTransfer({ phase: 'confirm', id, plan });
    }).catch(error => fail(signal, error));
  }

  function confirm() {
    if (!host || transfer.phase !== 'confirm' || reviewedPlan.current === transfer.plan) return;
    const signal = begin();
    setTransfer({ phase: 'applying', id: transfer.id });
    reviewedPlan.current = transfer.plan;
    void applyNativePlan(transfer.plan, crypto.randomUUID(), signal)
      .then(op => reconcile(host.target, transfer.id, op, signal))
      .catch(error => fail(signal, error));
  }

  function cancel() {
    if (host && transfer.phase === 'tracking') {
      const signal = begin();
      setTransfer({ phase: 'applying', id: transfer.id });
      void readNativeOperation(transfer.operation.operationId, signal, true)
        .then(op => reconcile(host.target, transfer.id, op, signal))
        .catch(error => fail(signal, error));
    } else {
      action.current?.abort();
      setTransfer({ phase: 'idle' });
    }
  }

  return {
    host, transfer, opener, review, confirm, cancel, marketRevision,
    // The modal excludes background actions. Keep the trigger focusable for Escape.
    busy: !canRefresh && transfer.phase !== 'confirm',
    reload: () => setRefresh(value => value + 1),
  };
}

export type ManagedNative = ReturnType<typeof useManagedNative>;
