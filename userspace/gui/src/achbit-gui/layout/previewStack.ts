import type { PreviewRect } from '../../services/computerPreview';

/** Back window at upper left, front window down and to the right. The capture's aspect ratio,
 * not an enclosing card, sets its visible bounds. All slots share one origin, including portraits. */
export function previewStack(area: PreviewRect, index: number, count: number, aspect?: number) {
  const depth = Math.max(2, count - 1); // reserve the first three positions as targets arrive or leave
  const width = Math.min(202, area.width * .82), height = Math.min(148, area.height * .78);
  const dx = Math.min(28, (area.width - width) / depth), dy = Math.min(22, (area.height - height) / depth);
  return { left: area.right - width - (depth - index) * dx, top: area.top + index * dy,
    width: aspect && aspect > 0 ? Math.min(width, height * aspect) : width };
}
