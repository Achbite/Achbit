import type { NativePage } from '../../services/nativeBrowser';

/** Layout owns its bind generation. A delayed catalogue update must not roll back
 * the activation selected by Reader, even when the physical bounds are identical. */
export function browserLayoutActivation(page: NativePage, request: NativePage | null) {
  const same = request && request.hostInstanceId === page.hostInstanceId && request.windowLabel === page.windowLabel
    && request.sessionId === page.sessionId && request.previewId === page.previewId;
  return same ? Math.max(page.surface.activationId, request.surface.activationId) : page.surface.activationId;
}

export function clippedBrowserBounds(rect: { x: number; y: number; width: number; height: number }, width: number, height: number) {
  const x = Math.max(0, rect.x), y = Math.max(0, rect.y);
  return { x, y, width: Math.max(0, Math.min(width, rect.x + rect.width) - x), height: Math.max(0, Math.min(height, rect.y + rect.height) - y) };
}

export const browserOverlaySelector = 'dialog[open], [role="dialog"][aria-modal="true"], .settings-center-overlay, details[data-native-overlay][open], [data-native-overlay]:not(details)';

type Bounds = ReturnType<typeof clippedBrowserBounds>;
type ChatFrame = [left: number, top: number, width: number, height: number, radius: number];

// Hosts without shaped child views can still show the largest unobstructed rectangle.
function alongsideChat(bounds: Bounds, [left, top, w, h]: ChatFrame): Bounds {
  const { x, y, width, height } = bounds;
  return [
    { ...bounds, width: Math.max(0, left - x) },
    { ...bounds, height: Math.max(0, top - y) },
    { ...bounds, x: left + w, width: Math.max(0, x + width - left - w) },
    { ...bounds, y: top + h, height: Math.max(0, y + height - top - h) },
  ].reduce((a, b) => a.width * a.height >= b.width * b.height ? a : b);
}

export function measureBrowserSurface(surface: HTMLElement, active: boolean, supportsChatOverlay = false) {
  if (!active) return { visible: false, reason: 'inactive' };
  let bounds = clippedBrowserBounds(surface.getBoundingClientRect(), window.innerWidth, window.innerHeight);
  if (bounds.width < 1 || bounds.height < 1) return { ...bounds, visible: false, reason: 'emptyBounds' };
  let chat: ChatFrame | undefined;
  for (const element of document.querySelectorAll<HTMLElement>(browserOverlaySelector)) {
    const rect = element.getBoundingClientRect();
    if (!rect.width || !rect.height || rect.right <= bounds.x || rect.left >= bounds.x + bounds.width
      || rect.bottom <= bounds.y || rect.top >= bounds.y + bounds.height) continue;
    const style = getComputedStyle(element);
    if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') continue;
    if (element.dataset.nativeOverlay !== 'chat') return { ...bounds, visible: false, reason: 'covered' };
    chat = [rect.x, rect.y, rect.width, rect.height,
      Math.min(rect.width / 2, rect.height / 2, parseFloat(style.borderTopLeftRadius) || 0)];
  }
  if (chat && supportsChatOverlay) return { ...bounds, visible: true, reason: 'visible', chat };
  if (chat) bounds = alongsideChat(bounds, chat);
  if (bounds.width < 1 || bounds.height < 1) return { ...bounds, visible: false, reason: 'covered' };
  return { ...bounds, visible: true, reason: 'visible' };
}
