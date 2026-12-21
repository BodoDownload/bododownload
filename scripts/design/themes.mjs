// https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html
// Evaluate the rendered color of glass sheets over every wall stop.
function composite(value, backdrop) {
  if (/^#[a-f\d]{6}$/i.test(value)) {
    return value.slice(1).match(/../g).map(channel => parseInt(channel, 16) / 255);
  }
  const channels = /^rgba\((\d+),\s*(\d+),\s*(\d+),\s*(\d*\.?\d+)\)$/.exec(value);
  if (!channels || !backdrop) throw new Error(`Unexpected Flow color: ${value}`);
  const [r, g, b, alpha] = channels.slice(1).map(Number);
  if (alpha > 1 || Math.max(r, g, b) > 255) throw new Error(`Invalid Flow color: ${value}`);
  return [r, g, b].map((v, i) => alpha * v / 255 + (1 - alpha) * backdrop[i]);
}

function luminance(rgb) {
  const [r, g, b] = rgb.map(v => v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

export function validateThemes(theme) {
  const ids = new Set();
  for (const { id, color, wall } of theme.list) {
    if (!id || ids.has(id)) throw new Error(`Invalid or duplicate theme ID: ${id}`);
    ids.add(id);
    for (const stop of [color.bg, ...(wall?.stops ?? [])]) {
      const base = composite(stop);
      for (const role of ['wall', 'surface', 'sheet', 'accent']) {
        const bg = role === 'wall' ? base : composite(color[role], base);
        for (const label of role === 'accent' ? ['on-accent'] : ['ink', 'mute', 'danger-ink']) {
          const paper = luminance(bg);
          const ink = luminance(composite(color[label], bg));
          const ratio = (Math.max(paper, ink) + 0.05) / (Math.min(paper, ink) + 0.05);
          if (ratio < 4.5) {
            throw new Error(`${id} ${label} on ${role} over ${stop} has ${ratio.toFixed(3)}:1 contrast, minimum 4.5:1`);
          }
        }
      }
    }
  }
  for (const id of Object.values(theme.default)) {
    if (!ids.has(id)) throw new Error(`Missing default theme: ${id}`);
  }
  for (const [id, other] of Object.entries(theme.pairs)) {
    if (!ids.has(id) || !ids.has(other) || theme.pairs[other] !== id) {
      throw new Error(`Invalid theme pairing: ${id} and ${other}`);
    }
  }
}
