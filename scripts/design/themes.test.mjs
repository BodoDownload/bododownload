import assert from 'node:assert/strict';
import test from 'node:test';
import tokens from '../../design/tokens.json' with { type: 'json' };
import { validateThemes } from './themes.mjs';

const { theme } = tokens;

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
