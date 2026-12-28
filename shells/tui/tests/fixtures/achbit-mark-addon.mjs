// Browser comparison fixture only. Native terminals render the unmodified PTY output.
const topRow = '▄̲▀▀▄̲ ▄̲▀▀▀';
const bottomRow = ['█', '▀▀', '█', ' ', '▄̲', '▄▄▄'];

// A single nine-cell gradient keeps the brush width aligned on fractional cells.
// Paint only the three columns where a lower half block joins the next row.
const stems = [0, 3, 5].map(column => {
  // Cover half a device pixel of rounding on each edge at 2x.
  const left = `calc(${100 * column / 9}% - 0.25px)`;
  const right = `calc(${100 * (column + 1) / 9}% + 0.25px)`;
  return `transparent ${left}, currentColor ${left} ${right}, transparent ${right}`;
});
const joins = `linear-gradient(to right, ${stems.join(', ')}) bottom / 100% 3px no-repeat`;

function findMark(terminal) {
  const { element, options, buffer } = terminal;
  if (element?.ownerDocument.defaultView?.devicePixelRatio !== 2 ||
      options.lineHeight !== 1.23 || options.fontSize !== 18 || options.letterSpacing ||
      !/^\s*['"]?Menlo['"]?\s*(,|$)/i.test(options.fontFamily)) return;

  // The DOM renderer groups identical runs into spans. Leave other renderers,
  // selections and unfamiliar layouts alone, even if the text looks similar.
  const rows = element.querySelector('.xterm-rows')?.children;
  if (!rows) return;
  const cli = buffer.active.type === 'normal';
  const index = cli ? 1 : 0;
  const top = rows[index]?.children;
  const bottom = rows[index + 1]?.children;
  const upper = top?.[1];
  if (upper?.textContent !== topRow || !bottom ||
      (cli ? top[3]?.textContent !== 'Achbit CLI' : bottom[8]?.textContent.trim() !== 'Achbit') ||
      !bottomRow.every((text, i) => bottom[i + 1]?.textContent === text)) return;

  const corner = bottom[5];
  const ink = upper.style.color;
  if (!ink || upper.style.background || upper.style.backgroundColor || upper.style.backgroundImage || corner.style.boxShadow ||
      ![1, 3, 5].every(i => bottom[i].style.backgroundColor === ink)) return;
  return { upper, corner, first: rows[index], second: rows[index + 1] };
}

export class AchbitMarkAddon {
  #subscription;
  #mark;
  #redraw;

  activate(terminal) {
    // loadAddon wraps dispose before activation. Calling it here unregisters the addon.
    if (this.#subscription) return;
    const paint = () => {
      this.#clear();
      this.#mark = findMark(terminal);
      if (!this.#mark) return;
      const { upper, corner } = this.#mark;
      upper.style.background = joins;
      // The same half block in reverse video leaves a light edge below C.
      corner.style.boxShadow = 'inset 0 -3px currentColor';

      // xterm can redraw spans for a font or selection change without
      // emitting onRender. Watch only these two rows and only child changes.
      const { MutationObserver } = terminal.element.ownerDocument.defaultView;
      if (MutationObserver) {
        this.#redraw ??= new MutationObserver(paint);
        this.#redraw.observe(this.#mark.first, { childList: true });
        this.#redraw.observe(this.#mark.second, { childList: true });
      }
    };
    this.#subscription = terminal.onRender(({ start }) => {
      if (start <= 2) paint();
    });
    paint();
  }

  #clear() {
    if (!this.#mark) return;
    this.#redraw?.disconnect();
    this.#mark.upper.style.background = '';
    this.#mark.corner.style.boxShadow = '';
    this.#mark = undefined;
  }

  dispose() {
    this.#subscription?.dispose();
    this.#subscription = undefined;
    this.#clear();
    this.#redraw = undefined;
  }
}
