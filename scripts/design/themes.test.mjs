import assert from 'node:assert/strict';
import test from 'node:test';
import tokens from '../../design/tokens.json' with { type: 'json' };
import { brandColor, validateBrandPalette, validateThemes } from './themes.mjs';

const { theme } = tokens;

test('the mascot keeps light accents and stays legible across theme changes', () => {
  const palette = Object.fromEntries(theme.list.map(t => [t.id, brandColor(t)]));
  assert.equal(palette.lime, theme.list.find(t => t.id === 'lime').color.accent);
  assert.equal(palette.monodark, '#ffffff');
  assert.doesNotThrow(() => validateBrandPalette(palette));
  assert.throws(() => validateBrandPalette({ mono: '#000000' }), /mono mascot on brand tile/);
  // Both endpoints clear 3:1. Their darker midpoint would lose contrast.
  assert.throws(() => validateBrandPalette({ a: '#4c79f2', b: '#c36443' }), /b to a mascot frame/);
});

test('completed filenames and metadata meet 4.5:1 during focus and the entire completion fade', () => {
  assert.doesNotThrow(() => validateThemes(theme));
  const selection = overrides => validateThemes({ ...theme, selection: { ...theme.selection, ...overrides } });
  // Reversing the accent and surface weights caused the Lime Night regression.
  assert.throws(() => selection({ opacity: 0.78 }), /lime-night filename on selection/);
  assert.throws(() => selection({ secondaryInk: theme.secondaryInk }), /metadata on selection/);
  // On Aurora this is legible over its base color but fails over a gradient stop.
  assert.throws(() => selection({ secondaryInk: 0.9 }), /aurora metadata on selection over #123d4a/);
  assert.throws(() => validateThemes({ ...theme, secondaryInk: 0.5 }), /metadata on completion frame/);
  for (const opacity of [0, NaN, 1.1]) {
    assert.throws(() => selection({ opacity }), /Invalid row color weight/);
  }
});

test('theme IDs are unique and light/dark references resolve both ways', () => {
  assert.doesNotThrow(() => validateThemes(theme));
  const copy = structuredClone(theme);
  copy.list.push(copy.list[0]);
  assert.throws(() => validateThemes(copy), /duplicate theme ID/);
  assert.throws(() => validateThemes({ ...theme, pairs: { lime: 'mono' } }), /Invalid theme pairing/);
  assert.throws(() => validateThemes({ ...theme, default: { dark: 'missing' } }), /Missing default/);
});

test('text stays legible on glass, accent fills and every gradient stop', () => {
  const copy = structuredClone(theme);
  const dune = copy.list.find(t => t.id === 'dune');
  const color = dune.color;
  dune.color = { ...color, 'danger-ink': '#8f1d16' };
  assert.throws(() => validateThemes(copy), /dune danger-ink on wall .*4\.363/);
  dune.color = { ...color, sheet: 'rgba(0,0,0,.95)' };
  assert.throws(() => validateThemes(copy), /dune ink on sheet/);
  dune.color = { ...color, 'on-accent': color.accent };
  assert.throws(() => validateThemes(copy), /dune on-accent on accent/);
  dune.color = { ...color, surface: 'rgba(300,0,0,.4)' };
  assert.throws(() => validateThemes(copy), /Invalid Flow color/);
});
