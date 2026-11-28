import { paletteContrastInk } from './palette';

/* Only the resolved appearance travels between the two documents. Never forward the settings store. */
const colors = ['--ac-surface', '--ac-surface-raised', '--ac-surface-hover', '--ac-surface-active', '--ac-border',
  '--ac-foreground', '--ac-foreground-strong', '--ac-muted', '--ac-success', '--ac-success-soft', '--ac-accent', '--ac-danger'] as const;

export function captureCompletionAppearance(language: string, surface: HTMLElement | null): string {
  const root = document.documentElement;
  // A theme can scope its semantic colors to the workbench instead of :root.
  const style = getComputedStyle(surface ?? root);
  return JSON.stringify({ language, dark: root.dataset.theme === 'dark',
    font: style.getPropertyValue('--ac-font-ui').trim(), scale: Number(style.getPropertyValue('--ac-ui-font-scale')) || 1,
    colors: Object.fromEntries(colors.map(key => [key, style.getPropertyValue(key).trim()])) });
}

// Sample paper and ink once per delivery, not per animation frame. The browser composites
// translucent overrides and resolves CSS theme colors without a second color parser.
function applyStampContrast(root: HTMLElement) {
  const swatch = document.createElement('canvas');
  swatch.width = 2; swatch.height = 1;
  const ctx = swatch.getContext('2d', { willReadFrequently: true });
  if (!ctx) return;
  const style = getComputedStyle(root);
  for (const key of [root.dataset.theme === 'dark' ? '--ac-shadow-color' : '--ac-fixed-white', '--ac-surface', '--ac-surface-raised']) {
    ctx.fillStyle = style.getPropertyValue(key).trim(); ctx.fillRect(0, 0, 2, 1);
  }
  ctx.fillStyle = style.getPropertyValue('--ac-success').trim(); ctx.fillRect(1, 0, 1, 1);
  const [r, g, b, , red, green, blue] = ctx.getImageData(0, 0, 2, 1).data;
  root.style.setProperty('--reminder-stamp-paper', `rgb(${r},${g},${b})`);
  root.style.setProperty('--reminder-stamp-ink', paletteContrastInk(red, green, blue));
}

export function applyCompletionAppearance(raw: string | null): void {
  const root = document.documentElement;
  root.dataset.theme = matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  if (!raw) return;
  let value;
  try { value = JSON.parse(raw); } catch { return; }
  if (!value || typeof value !== 'object') return;
  if (typeof value.dark === 'boolean') root.dataset.theme = value.dark ? 'dark' : 'light';
  if (value.language === 'en-US' || value.language === 'zh-CN') root.lang = value.language;
  if (typeof value.scale === 'number' && value.scale >= 12 / 14 && value.scale <= 18 / 14) root.style.setProperty('--ac-ui-font-scale', String(value.scale));
  if (typeof value.font === 'string' && CSS.supports('font-family', value.font)) root.style.setProperty('--ac-font-ui', value.font);
  for (const key of colors) {
    const color = value.colors?.[key];
    if (typeof color === 'string' && CSS.supports('color', color)) root.style.setProperty(key, color);
  }
  applyStampContrast(root);
}
