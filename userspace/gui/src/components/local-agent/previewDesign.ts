/** Optional, inert author metadata from the immutable HTML, not a Session record or executable Host command. */
export type PreviewValue = string | number | boolean;
type Named = { id: string; label: string };
export type PreviewControl = Named & (
  | { type: 'range'; min: number; max: number; step: number; default: number }
  | { type: 'choice'; options: string[]; default: string }
  | { type: 'color'; default: string }
  | { type: 'toggle'; default: boolean }
);
export type PreviewDesign = { pages: Named[]; navigation: 'pages' | 'segments'; controls: PreviewControl[]; applicationUrl?: string };
export type PreviewView = { page: string | null; values: Record<string, PreviewValue> };
const record = (v: unknown): v is Record<string, unknown> => !!v && typeof v === 'object' && !Array.isArray(v);
const text = (v: unknown): v is string => typeof v === 'string' && !!v.trim() && v.length <= 96;
const number = (v: unknown): v is number => typeof v === 'number' && Number.isFinite(v);
function named(v: unknown): v is Named & Record<string, unknown> {
  return record(v) && typeof v.id === 'string' && /^[A-Za-z][\w-]{0,47}$/u.test(v.id) && text(v.label);
}
function readControl(v: unknown): PreviewControl | null {
  if (!named(v)) return null;
  const { id, label, type, default: initial, min, max, step = 1, options } = v;
  if (type === 'range' && number(min) && number(max) && min < max && number(step) && step > 0 && number(initial) && initial >= min && initial <= max) {
    const ticks = (initial - min) / step;
    if (Number.isFinite(ticks) && Math.abs(ticks - Math.round(ticks)) < 1e-7) return { id, label, type, min, max, step, default: initial };
  }
  if (type === 'choice' && Array.isArray(options) && options.length >= 2 && options.length <= 24 && options.every(text)
    && new Set(options).size === options.length && typeof initial === 'string' && options.includes(initial)) return { id, label, type, options, default: initial };
  if (type === 'toggle' && typeof initial === 'boolean') return { id, label, type, default: initial };
  if (type === 'color' && typeof initial === 'string' && /^#[\da-f]{6}$/iu.test(initial)) return { id, label, type, default: initial.toLowerCase() };
  return null;
}

/** Unknown/invalid declarations fall back to the normal interactive canvas. No DOM or filename inference. */
export function parsePreviewDesign(source?: string | null): PreviewDesign | null {
  if (!source || source.length > 32768) return null;
  try {
    const raw: unknown = JSON.parse(source);
    if (!record(raw) || raw.version !== 1) return null;
    const { pages = [], controls = [], navigation = 'pages' } = raw;
    if (!Array.isArray(pages) || pages.length > 32 || !pages.every(named) || new Set(pages.map(p => p.id)).size !== pages.length
      || !Array.isArray(controls) || controls.length > 16 || (navigation !== 'pages' && navigation !== 'segments')) return null;
    const fields: PreviewControl[] = [];
    for (const entry of controls) {
      const field = readControl(entry);
      if (!field || fields.some(c => c.id === field.id)) return null;
      fields.push(field);
    }
    let applicationUrl: string | undefined;
    if (raw.applicationUrl !== undefined) {
      if (typeof raw.applicationUrl !== 'string' || raw.applicationUrl.length > 2048) return null;
      const url = new URL(raw.applicationUrl);
      if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password) return null;
      applicationUrl = url.href;
    }
    if (!pages.length && !fields.length && !applicationUrl) return null;
    return { pages: pages.map(({ id, label }) => ({ id, label })), controls: fields, navigation: navigation === 'segments' ? 'segments' : 'pages', applicationUrl };
  } catch { return null; }
}
export function initialPreviewView(design: PreviewDesign): PreviewView {
  return { page: design.pages[0]?.id ?? null, values: Object.fromEntries(design.controls.map(field => [field.id, field.default])) };
}
