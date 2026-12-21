import assert from 'node:assert/strict';
import test from 'node:test';
import tokens from '../../design/tokens.json' with { type: 'json' };
import { validateThemes } from './themes.mjs';

const { theme } = tokens;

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
