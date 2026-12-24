import { contentImage, rasterizeSvg, renderElementPng } from './contentImage';

// html-to-image repeats the complete computed style on every cell. Large
// data URLs can fail to decode in WebKit before a canvas is even allocated.
function shareTableStyles(svg: Document, table: HTMLTableElement) {
  // The snapshot library rounds down even inherited font sizes on inline text.
  const text = 'th, td, strong, em, del, code, a';
  const originals = table.querySelectorAll(text);
  svg.querySelectorAll<HTMLElement>(text).forEach((element, index) => {
    const source = originals[index];
    if (source) element.style.fontSize = getComputedStyle(source).fontSize;
  });
  const rules = new Map<string, string>();
  for (const element of svg.querySelectorAll('[style]')) {
    const css = element.getAttribute('style')!;
    const name = rules.get(css) ?? 'table-export-' + rules.size;
    rules.set(css, name);
    element.classList.add(name);
    element.removeAttribute('style');
  }
  const sheet = svg.createElementNS('http://www.w3.org/2000/svg', 'style');
  sheet.textContent = Array.from(rules, ([css, name]) => '.' + name + '{' + css + '}').join('\n');
  svg.documentElement.prepend(sheet);
}

// Scale the bitmap uniformly, keeping the complete table in SVG coordinates.
export function tableImageScale(width: number, height: number) {
  const maxEdge = 32760;
  const maxPixels = 48_000_000;
  return Math.min(2, maxEdge / Math.max(width, height), Math.sqrt(maxPixels / (width * height)));
}

export async function tableImage(table: HTMLTableElement | null) {
  if (!table) throw new Error('The table is no longer available.');
  const { toSvg } = await import('html-to-image');
  const png = await renderElementPng(table, toSvg, (svg, width, height, background) =>
    rasterizeSvg(svg, width, height, background, tableImageScale(width, height)), {
    populate: svg => shareTableStyles(svg, table),
  });
  return contentImage(png, 'table');
}
