const REVEAL_WINDOW_MS = 120;
const FRAME_INTERVAL_MS = 30;
const PHRASE_LENGTH = 12;
const graphemes = typeof Intl.Segmenter === 'function' ? new Intl.Segmenter(undefined, { granularity: 'grapheme' }) : null;

/** Keep the visible frontier on whole graphemes and nearby word boundaries.
 * Never re-segment a whole growing transcript on each animation frame. */
function readableBoundary(source: string, previous: number, wanted: number): number {
  if (wanted >= source.length) return source.length;
  const from = Math.max(0, wanted - 48);
  const window = source.slice(from, wanted + 48);
  const cluster = graphemes?.segment(window).containing(wanted - from - 1);
  const end = cluster ? from + cluster.index + cluster.segment.length : wanted;
  const tail = source.slice(Math.max(previous, end - 12), end);
  const incomplete = /[A-Za-z0-9_]+$/u.exec(tail);
  if (incomplete && /[A-Za-z0-9_]/u.test(source[end] ?? '') && incomplete[0].length < 12 &&
      end - incomplete[0].length > previous) return end - incomplete[0].length;
  return end;
}

/** Reveal only received text. Each active window catches up within 120 ms,
 * regardless of chunk size; new arrivals cannot extend an existing deadline. */
export class StreamingTextBuffer {
  private source: string;
  private length: number;
  private deadline = 0;
  private pacing = false;
  private lastFrame = 0;

  constructor(text = '') {
    this.source = text;
    this.length = text.length;
  }

  get text(): string { return this.source.slice(0, this.length); }
  get complete(): boolean { return this.length === this.source.length; }

  update(text: string, now: number): void {
    if (text === this.source) return;
    if (!text.startsWith(this.source)) {
      // A replacement is authoritative, never interpolate through the old text.
      this.source = text;
      this.length = text.length;
      return;
    }
    if (this.complete) {
      this.pacing = false;
      this.deadline = now + REVEAL_WINDOW_MS;
      this.lastFrame = now;
    }
    this.source = text;
  }

  advance(now: number): string {
    if (this.complete || now <= this.lastFrame) return this.text;
    const remaining = this.source.length - this.length;
    // Short phrases appear together. Once a burst starts, keep its last few
    // words on the same clock instead of dumping the tail in one frame.
    if (remaining > PHRASE_LENGTH) this.pacing = true;
    if (!this.pacing) {
      if (remaining < 8 && now - this.lastFrame < 48 && !/[。！？.!?\n]$/u.test(this.source)) return this.text;
      this.length = this.source.length;
      return this.text;
    }
    const elapsed = now - this.lastFrame;
    if (now < this.deadline && remaining <= 120 && elapsed < FRAME_INTERVAL_MS) return this.text;
    const fraction = now >= this.deadline ? 1 : elapsed / (this.deadline - this.lastFrame);
    const wanted = this.length + Math.max(2, Math.ceil(remaining * fraction));
    this.length = readableBoundary(this.source, this.length, wanted);
    // Keep UTF-16 surrogate pairs intact while revealing Unicode text.
    const previous = this.source.charCodeAt(this.length - 1);
    const next = this.source.charCodeAt(this.length);
    if (previous >= 0xd800 && previous <= 0xdbff && next >= 0xdc00 && next <= 0xdfff) this.length += 1;
    this.lastFrame = now;
    return this.text;
  }
}
