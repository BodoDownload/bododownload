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

function contrast(foreground, background) {
  const ink = luminance(foreground);
  const paper = luminance(background);
  return (Math.max(paper, ink) + 0.05) / (Math.min(paper, ink) + 0.05);
}

function checkContrast(foreground, background, description, minimum = 4.5) {
  const ratio = contrast(foreground, background);
  if (ratio < minimum) {
    throw new Error(`${description} has ${ratio.toFixed(3)}:1 contrast, minimum ${minimum}:1`);
  }
}

function blend(foreground, background, weight) {
  return foreground.map((channel, i) => channel * weight + background[i] * (1 - weight));
}

// Body fill of the pixel octopus in design/brand/app-icon.svg.
const mascot = composite('#30313a');

// A single opaque color sits behind the mascot and shows through the goggles.
// Keep the accent where possible. Reserve a little contrast above 3:1 because
// a fade between two bright hues can be darker than either end of the fade.
export function brandColor({ color }) {
  const accent = composite(color.accent);
  for (let step = 0; step <= 255; step++) {
    const tint = blend([1, 1, 1], accent, step / 255).map(c => Math.round(c * 255) / 255);
    if (contrast(mascot, tint) >= 3.5) {
      return '#' + tint.map(c => Math.round(c * 255).toString(16).padStart(2, '0')).join('');
    }
  }
  throw new Error(`Cannot find a legible mascot tile for ${color.accent}`);
}

export function validateBrandPalette(palette) {
  const entries = Object.entries(palette).map(([key, hex]) => [key, composite(hex)]);
  for (const [i, [name, color]] of entries.entries()) {
    checkContrast(mascot, color, `${name} mascot on brand tile`, 3);
    for (const [other, target] of entries.slice(0, i)) {
      for (let step = 1; step < 255; step++) {
        const frame = blend(color, target, step / 255).map(c => Math.round(c * 255) / 255);
        checkContrast(mascot, frame, `${name} to ${other} mascot frame ${step}/255`, 3);
      }
    }
  }
}

// A focused row is the bright end of the completion fade. The tint sits
// over the existing surface, which can itself be translucent over a wall.
function checkHighlight(theme, { id, color }, base, stop) {
  const surface = composite(color.surface, base);
  const ink = composite(color.ink);
  const bg = composite(color.bg);
  const accent = composite(color.accent);
  const secondary = blend(ink, bg, theme.secondaryInk);
  const selected = blend(ink, bg, theme.selection.secondaryInk);
  for (let step = 255; step >= 0; step--) {
    const progress = step / 255;
    const backdrop = blend(accent, surface, theme.selection.opacity * progress);
    const state = step === 255 ? 'selection' : `completion frame ${step}/255`;
    checkContrast(ink, backdrop, `${id} filename on ${state} over ${stop}`);
    checkContrast(blend(selected, secondary, progress), backdrop, `${id} metadata on ${state} over ${stop}`);
  }
}

export function validateThemes(theme) {
  for (const value of [theme.secondaryInk, theme.selection.opacity, theme.selection.secondaryInk]) {
    if (!Number.isFinite(value) || value <= 0 || value > 1) throw new Error(`Invalid row color weight: ${value}`);
  }
  const ids = new Set();
  for (const entry of theme.list) {
    const { id, color, wall } = entry;
    if (!id || ids.has(id)) throw new Error(`Invalid or duplicate theme ID: ${id}`);
    ids.add(id);
    for (const stop of [color.bg, ...(wall?.stops ?? [])]) {
      const base = composite(stop);
      for (const role of ['wall', 'surface', 'sheet', 'accent']) {
        const bg = role === 'wall' ? base : composite(color[role], base);
        for (const label of role === 'accent' ? ['on-accent'] : ['ink', 'mute', 'danger-ink']) {
          checkContrast(composite(color[label], bg), bg, `${id} ${label} on ${role} over ${stop}`);
        }
      }
      checkHighlight(theme, entry, base, stop);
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
