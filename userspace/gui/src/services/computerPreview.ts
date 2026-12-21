import { getHostConnectionHeaders, getKernelApiBase } from './hostTarget';

export function computerPreviewSources(platform: string) {
  return { desktop: /Mac|Win/.test(platform), browser: /Mac|Win/.test(platform) };
}

export type PreviewSource = 'desktop' | 'browser';
/** Workbench-local display state only, separate from Host targets and Session facts. */
// Keys may name a source diagnostic or one exact window in that source.
export type PreviewDismissals = Record<string, { runId: string; sources: readonly string[] }>;
export function isPreviewDismissed(state: PreviewDismissals, sessionId: string | null, runId: string | null, source: string) {
  const entry = sessionId ? state[sessionId] : undefined;
  return Boolean(entry && entry.runId === runId && entry.sources.includes(source));
}
export function dismissPreview(state: PreviewDismissals, sessionId: string, runId: string, source: string): PreviewDismissals {
  const previous = state[sessionId];
  const sources = previous?.runId === runId ? previous.sources : [];
  if (sources.includes(source)) return state;
  return { ...state, [sessionId]: { runId, sources: [...sources, source] } };
}

export function restoreWindowPreview(state: PreviewDismissals, sessionId: string, runId: string, key: string): PreviewDismissals {
  if (!isPreviewDismissed(state, sessionId, runId, key)) return state;
  return { ...state, [sessionId]: { runId, sources: state[sessionId].sources.filter(id => id !== key) } };
}

export interface PreviewFrame { sequence: number; capturedAt: string; width: number; height: number; dataUrl: string; contentKind?: 'image' | 'viewport' }

/** Browser thumbnails have their own bounds, never a new operating viewport. */
export function previewFrameConstraints(frame: PreviewFrame | undefined, width: number, maxHeight: number) {
  if (!frame?.contentKind) return { width, maxHeight };
  const height = Math.min(240, maxHeight);
  return { width: frame.contentKind === 'image' ? Math.min(width, height * frame.width / frame.height) : width, maxHeight: height };
}
export interface DesktopPreviewTarget { windowId: number; generation?: number; observationId?: string; pid: number; app: string; title: string; width: number; height: number }
export interface BrowserPreviewTarget { previewId: string; url: string; title?: string; hostInstanceId: string; windowLabel: string; sessionId: string; visibleActivationId?: number | null }

/** A late native layout settles only the timeout for the exact same activation, not a focus or capture failure. */
export function previewActivationRecovered(target: PreviewWindowTarget | undefined, error: string | undefined) {
  if (!target || !('previewId' in target) || !target.visibleActivationId || !error) return false;
  const failure = `native_browser_page_not_visible: ${target.previewId}; reason=surfaceNotMounted; session=${target.sessionId}; activationId=${target.visibleActivationId}`;
  return error === failure || error === `Error: ${failure}`;
}
export const PREVIEW_POSITION_MAX_MS = 900;
interface NativePointer { x: number; y: number; coordinateSpace: 'target-normalized'; remainingMs: number; sharing?: { state: string } }
/** Workbench-local deadline. Never trust a clock or a deadline supplied by a remote Host. */
interface PreviewPosition { x: number; y: number; expiresAt: number }
export interface ComputerPreview<T = DesktopPreviewTarget, P = PreviewPosition> {
  state: string;
  reason?: string;
  pending?: boolean;
  target?: T;
  frame?: PreviewFrame;
  frameError?: string;
  pointer?: P;
}

export function targetIdentity(target: DesktopPreviewTarget | BrowserPreviewTarget | undefined): string | undefined {
  return !target ? undefined : 'previewId' in target
    ? `${target.hostInstanceId}:${target.windowLabel}:${target.sessionId}:${target.previewId}`
    : `${target.windowId}:${target.generation ?? target.observationId}`;
}

type PreviewSample<T> = ComputerPreview<T, NativePointer>;
function sameFrameTarget(a: PreviewWindowTarget | undefined, b: PreviewWindowTarget) {
  if (!a || targetIdentity(a) !== targetIdentity(b)) return false;
  return 'previewId' in b ? 'previewId' in a && b.url === a.url
    : 'windowId' in a && a.pid === b.pid && a.app === b.app && a.width === b.width && a.height === b.height;
}
function localPosition(point: NativePointer | undefined, requestedAt: number, now: number): PreviewPosition | undefined {
  if (!point || point.coordinateSpace !== 'target-normalized' || (point.sharing && point.sharing.state !== 'active')
    || !Number.isFinite(point.x) || point.x < 0 || point.x >= 1 || !Number.isFinite(point.y) || point.y < 0 || point.y >= 1
    || !Number.isInteger(point.remainingMs) || point.remainingMs <= 0 || point.remainingMs > PREVIEW_POSITION_MAX_MS || requestedAt > now) return;
  // Debit the entire round trip: a delayed reply can shorten feedback but cannot revive it.
  const expiresAt = requestedAt + point.remainingMs;
  return expiresAt > now ? { x: point.x, y: point.y, expiresAt } : undefined;
}
/** Terminal targets have no live preview; their diagnostic response remains
 * intact. A delta frame belongs only to its exact, still-active target. */
export function acceptPreview<T extends PreviewWindowTarget>(previous: ComputerPreview<T> | null, next: PreviewSample<T>, requestedAt = Date.now()): ComputerPreview<T> | null {
  if (next.state === 'closed' || next.state === 'stopped') return null;
  if (next.pending) return previous ?? { state: 'starting' };
  if (next.state !== 'active' || !next.target) return { ...next, frame: undefined, pointer: undefined };
  const frame = next.frame ?? (!next.frameError && previous?.state === 'active' && sameFrameTarget(previous.target, next.target) ? previous.frame : undefined);
  const nativeTarget = 'windowId' in next.target && Number.isSafeInteger(next.target.generation) && (next.target.generation ?? 0) > 0;
  const pointer = nativeTarget && frame && !next.frameError ? localPosition(next.pointer, requestedAt, Date.now()) : undefined;
  return { ...next, frame, pointer };
}

export type PreviewWindowTarget = DesktopPreviewTarget | BrowserPreviewTarget;
export type PreviewReply<T extends PreviewWindowTarget> = PreviewSample<T> | { windows: PreviewSample<T>[]; sampledPreviewId?: string };
/** Card identity survives a new observation; frame and activation authority still require the exact generation. */
export function windowPreviewKey(source: PreviewSource, target?: PreviewWindowTarget) {
  return !target ? source : JSON.stringify('previewId' in target ? [source, target.hostInstanceId, target.windowLabel, target.sessionId, target.previewId]
    : [source, target.app, target.pid, target.windowId]);
}
export function reconcilePreviewWindows<T extends PreviewWindowTarget>(source: PreviewSource, previous: Map<string, ComputerPreview<T>>, reply: PreviewReply<T>, requestedAt = Date.now()) {
  if ('pending' in reply && reply.pending) return previous;
  const result = new Map<string, ComputerPreview<T>>();
  for (const next of 'windows' in reply ? reply.windows : [reply]) {
    const key = windowPreviewKey(source, next.target), old = previous.get(key);
    // A roster entry not sampled this turn retains its own verified pixels, never a previous URL/generation.
    const same = next.target && sameFrameTarget(old?.target, next.target);
    const view = next.pending && next.target ? (same && old ? old : { state: 'starting', target: next.target }) : acceptPreview(old ?? null, next, requestedAt);
    if (view && (view.target || view.reason || view.frameError) && !(view.state === 'inactive' && !view.reason)) result.set(key, view);
  }
  return result;
}

async function request<T>(path: string, input: object, signal?: AbortSignal): Promise<T> {
  const response = await fetch(`${getKernelApiBase()}/host/computer-preview${path}`, {
    method: 'POST', headers: { ...getHostConnectionHeaders(), 'content-type': 'application/json' },
    body: JSON.stringify(input), signal,
  });
  const body = await response.json();
  if (!response.ok || !body.ok) throw new Error(body.message || body.error || `HTTP ${response.status}`);
  return body.data as T;
}

export function readDesktopWindows(sessionId: string, runId: string, views: Map<string, ComputerPreview>, signal: AbortSignal) {
  const afterSequences: Record<string, number> = {};
  for (const { target, frame } of views.values()) if (target?.generation && frame) afterSequences[target.generation] = frame.sequence;
  return request<PreviewReply<DesktopPreviewTarget>>('', { sessionId, runId, afterSequences }, signal);
}
export function activateDesktopPreview(sessionId: string, runId: string, target: DesktopPreviewTarget, signal: AbortSignal) {
  return request<{ activated: boolean }>('/activate', { sessionId, runId, windowId: target.windowId, generation: target.generation }, signal);
}

export interface PreviewRect { left: number; top: number; right: number; bottom: number; width: number; height: number }

/** UiRegion mounts through display:contents wrappers; observe the boxes they actually render. */
export function previewRailElements(rail: Element): Element[] {
  return [...rail.children].flatMap(child => getComputedStyle(child).display === 'contents'
    ? previewRailElements(child) : child.getBoundingClientRect().height > 0 ? [child] : []);
}

export function constrainPreviewPosition(position: { left: number; top: number }, size: { width: number; height: number },
  bounds: PreviewRect, viewport: { width: number; height: number }, composerTop: number) {
  const minLeft = Math.max(0, bounds.left) + 12;
  const minTop = Math.max(0, bounds.top) + 12;
  const right = Math.min(viewport.width, bounds.right) - 12;
  const bottom = Math.min(viewport.height, bounds.bottom, composerTop) - 12;
  const width = Math.min(size.width, Math.max(0, right - minLeft));
  const maxHeight = Math.max(0, bottom - minTop);
  return {
    left: Math.min(Math.max(position.left, minLeft), Math.max(minLeft, right - width)),
    top: Math.min(Math.max(position.top, minTop), Math.max(minTop, bottom - Math.min(size.height, maxHeight))),
    width, maxHeight,
  };
}

/** Fit the bounded thumbnail to actual free rail space, or to the conversation beside Reader. */
export function previewPlacement(conversation: PreviewRect, rail: PreviewRect | null, cardsBottom: number, viewport: { width: number; height: number }, composerTop: number, index = 0) {
  const margin = 12;
  const stagger = index * 24;
  const area = rail && rail.width > 0 ? rail : conversation;
  const right = Math.min(area.right, viewport.width) - margin;
  const left = Math.max(area.left, 0) + margin;
  const top = Math.max(area.top + margin, rail ? cardsBottom + margin : area.top + margin, 0) + stagger;
  const bottom = Math.min(area.bottom, viewport.height, rail ? viewport.height : composerTop) - margin;
  const width = Math.min(240, Math.max(0, right - left));
  return { left: Math.max(left, right - width - stagger), top, width, maxHeight: Math.max(0, bottom - top) };
}
