// Lines up the first letter's ink with the ink of another element's first letter. At headline
// size a letter's side bearing is several pixels and differs by glyph (the stem of "P" sits further
// in than the apex of "A"), so a shared left edge looks ragged. The text changes rarely, so
// measuring it with a canvas on each change costs nothing.
const context = typeof document === 'undefined' ? null : document.createElement('canvas').getContext('2d');

function bearing(element: HTMLElement): number {
  const first = element.textContent?.trimStart()[0];
  if (!context || !first) return 0;
  const style = getComputedStyle(element);
  context.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  // Negative actualBoundingBoxLeft means the ink starts right of the pen position.
  return -context.measureText(first).actualBoundingBoxLeft;
}

/** `use:inkEdge={[reference, text]}`: shift the node so its first letter's ink meets the reference's. */
export function inkEdge(node: HTMLElement, [reference, _text]: [string, unknown]) {
  const align = () => {
    const target = node.parentElement?.querySelector<HTMLElement>(reference);
    if (!target) return;
    node.style.marginLeft = `${(bearing(target) - bearing(node)).toFixed(2)}px`;
  };
  void document.fonts?.ready.then(align);
  align();
  return { update: () => requestAnimationFrame(align) };
}
