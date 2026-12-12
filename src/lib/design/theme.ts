// Flow themes. Each theme supplies the base colour roles; flow.css derives the rest
// (ink-2, line, fill, danger tint) with color-mix so every theme stays consistent.
// Source of truth: design/themes.json and design/tokens.json.

export type ThemeMode = 'light' | 'dark';
export type ThemeGroup = 'color' | 'grad' | 'mono';
export type Appearance = 'auto' | 'light' | 'dark';

export type Theme = {
  id: string;
  name: string;
  mode: ThemeMode;
  group: ThemeGroup;
  bg: string;
  surface: string;
  ink: string;
  mute: string;
  accent: string;
  onAccent: string;
  danger: string;
  dangerInk?: string;
  /** Four file-kind hues. Lime defines all eight kinds itself. */
  hues: [string, string, string, string];
  kinds?: Partial<Record<Kind, string>>;
  wall?: string;
  glass?: boolean;
};

export type Kind = 'video' | 'disk' | 'data' | 'audio' | 'document' | 'archive' | 'image' | 'other';

const grad = (stops: string[]) => `linear-gradient(150deg, ${stops.join(', ')})`;

export const THEMES: Theme[] = [
  {
    id: 'lime', name: 'Lime', mode: 'light', group: 'color',
    bg: '#f3f1ea', surface: '#ffffff', ink: '#111110', mute: '#6b685f',
    accent: '#c6f36d', onAccent: '#111110', danger: '#e5484d', dangerInk: '#b3261e',
    hues: ['#ffb48a', '#c6f36d', '#9fd6ff', '#d4b8ff'],
    kinds: { video: '#ffb48a', disk: '#c6f36d', data: '#9fd6ff', audio: '#d4b8ff', document: '#ff9f9f', archive: '#f5d66b', image: '#9fe8d0', other: '#d8d5cc' },
  },
  {
    id: 'lime-night', name: 'Lime Night', mode: 'dark', group: 'color',
    bg: '#111110', surface: '#1c1b19', ink: '#f3f1ea', mute: '#a29e93',
    accent: '#c6f36d', onAccent: '#111110', danger: '#ff8a7a',
    hues: ['#7a4a33', '#4f6a24', '#2f5670', '#5a4682'],
    kinds: { video: '#7a4a33', disk: '#4f6a24', data: '#2f5670', audio: '#5a4682', document: '#7a3a3a', archive: '#6b5a24', image: '#2f6a5a', other: '#3a3935' },
  },
  { id: 'paper', name: 'Paper', mode: 'light', group: 'color', bg: '#fafaf8', surface: '#ffffff', ink: '#17181a', mute: '#646872', accent: '#2a5ff0', onAccent: '#ffffff', danger: '#c4321f', hues: ['#ffd2bd', '#cfe0ff', '#c9f0dc', '#e6d9ff'] },
  { id: 'terminal', name: 'Terminal', mode: 'dark', group: 'color', bg: '#0a0e0b', surface: '#101712', ink: '#d6f5d1', mute: '#7fa287', accent: '#3dff8b', onAccent: '#06210f', danger: '#ff6b5b', hues: ['#173d26', '#1c4a2d', '#123329', '#21412b'] },
  { id: 'ember', name: 'Ember', mode: 'dark', group: 'color', bg: '#17110e', surface: '#221915', ink: '#f7ebe3', mute: '#b39d90', accent: '#ff7a3d', onAccent: '#1c0d05', danger: '#ff6b6b', hues: ['#5a2c17', '#4a3a1a', '#3c2a2a', '#4b2a38'] },
  { id: 'ocean', name: 'Ocean', mode: 'dark', group: 'color', bg: '#0c1524', surface: '#132036', ink: '#e6f1ff', mute: '#93a7c4', accent: '#5ad1ff', onAccent: '#04202d', danger: '#ff7b8a', hues: ['#1e3a5c', '#16465a', '#24395f', '#33305e'] },
  { id: 'grape', name: 'Grape', mode: 'light', group: 'color', bg: '#f5f1ff', surface: '#ffffff', ink: '#1d1530', mute: '#685f80', accent: '#7c4dff', onAccent: '#ffffff', danger: '#c4321f', hues: ['#ffd6c4', '#e3d6ff', '#cde7ff', '#f4d2ec'] },
  { id: 'sakura', name: 'Sakura', mode: 'light', group: 'color', bg: '#fff5f6', surface: '#ffffff', ink: '#2a1418', mute: '#7c5a61', accent: '#ff5c8a', onAccent: '#2a0a12', danger: '#b3261e', hues: ['#ffd9c9', '#ffd3e0', '#d8ecff', '#e9dcff'] },
  { id: 'contrast', name: 'High contrast', mode: 'dark', group: 'color', bg: '#000000', surface: '#0d0d0d', ink: '#ffffff', mute: '#c8c8c8', accent: '#ffe600', onAccent: '#000000', danger: '#ff6b6b', hues: ['#3d2a00', '#3a3a00', '#00304a', '#2e0d4a'] },
  { id: 'aurora', name: 'Aurora', mode: 'dark', group: 'grad', glass: true, bg: '#10303a', surface: 'rgba(255,255,255,.08)', ink: '#effffa', mute: '#b2d4cd', accent: '#6dffc1', onAccent: '#062018', danger: '#ff9b8f', hues: ['rgba(109,255,193,.22)', 'rgba(126,180,255,.30)', 'rgba(196,140,255,.30)', 'rgba(255,170,120,.30)'], wall: grad(['#0b2b2a', '#123d4a', '#2a1f4d']) },
  { id: 'nebula', name: 'Nebula', mode: 'dark', group: 'grad', glass: true, bg: '#2c0e3f', surface: 'rgba(255,255,255,.08)', ink: '#fff0fe', mute: '#e1bfe6', accent: '#ff79d1', onAccent: '#2a0420', danger: '#ffb0a8', hues: ['rgba(255,121,209,.32)', 'rgba(140,160,255,.32)', 'rgba(255,190,120,.30)', 'rgba(180,120,255,.32)'], wall: grad(['#1a0b2e', '#3b0f4f', '#5a1446']) },
  { id: 'deepsea', name: 'Deep Sea', mode: 'dark', group: 'grad', glass: true, bg: '#062a35', surface: 'rgba(255,255,255,.07)', ink: '#e8fcff', mute: '#a6d0d7', accent: '#3ee6d4', onAccent: '#032421', danger: '#ffc2c2', hues: ['rgba(62,230,212,.22)', 'rgba(90,170,255,.28)', 'rgba(160,255,200,.18)', 'rgba(255,200,120,.28)'], wall: grad(['#051a2b', '#06343f', '#0a4a4a']) },
  { id: 'sorbet', name: 'Sorbet', mode: 'light', group: 'grad', glass: true, bg: '#ffd0d6', surface: 'rgba(255,255,255,.72)', ink: '#2a1420', mute: '#5f3a4b', accent: '#ff4f8b', onAccent: '#2a0414', danger: '#a8231b', hues: ['rgba(255,140,90,.38)', 'rgba(255,79,139,.30)', 'rgba(150,120,255,.32)', 'rgba(80,190,255,.32)'], wall: grad(['#ffd9c7', '#ffc2d6', '#e9d2ff']) },
  { id: 'citrus', name: 'Citrus', mode: 'light', group: 'grad', glass: true, bg: '#f0ffb8', surface: 'rgba(255,255,255,.70)', ink: '#1c2108', mute: '#4d5527', accent: '#ff8a00', onAccent: '#1c0d00', danger: '#a8231b', hues: ['rgba(255,138,0,.34)', 'rgba(140,200,0,.40)', 'rgba(0,170,200,.28)', 'rgba(255,90,120,.28)'], wall: grad(['#f7ffd1', '#e6ff9e', '#ffe7a3']) },
  { id: 'dune', name: 'Dune', mode: 'light', group: 'grad', glass: true, bg: '#efd2b3', surface: 'rgba(255,255,255,.62)', ink: '#2b1a10', mute: '#5c3f2e', accent: '#b8471f', onAccent: '#ffffff', danger: '#8f1d16', hues: ['rgba(184,71,31,.30)', 'rgba(220,160,60,.36)', 'rgba(90,140,170,.30)', 'rgba(150,90,140,.28)'], wall: grad(['#f6e7d2', '#efcfae', '#e2a98a']) },
  { id: 'mono', name: 'Mono', mode: 'light', group: 'mono', bg: '#ffffff', surface: '#f5f5f5', ink: '#000000', mute: '#595959', accent: '#000000', onAccent: '#ffffff', danger: '#000000', hues: ['#d6d6d6', '#c4c4c4', '#e4e4e4', '#cdcdcd'] },
  { id: 'monodark', name: 'Mono Dark', mode: 'dark', group: 'mono', bg: '#000000', surface: '#0f0f0f', ink: '#ffffff', mute: '#a6a6a6', accent: '#ffffff', onAccent: '#000000', danger: '#ffffff', hues: ['#333333', '#3d3d3d', '#2a2a2a', '#383838'] },
  { id: 'graphite', name: 'Graphite', mode: 'dark', group: 'mono', bg: '#2b2b2b', surface: '#353535', ink: '#f2f2f2', mute: '#b5b5b5', accent: '#dcdcdc', onAccent: '#111111', danger: '#ffffff', hues: ['#505050', '#5c5c5c', '#474747', '#555555'] },
  { id: 'eink', name: 'E-ink', mode: 'light', group: 'mono', bg: '#e9e7e1', surface: '#f4f2ec', ink: '#161616', mute: '#4a4a4a', accent: '#161616', onAccent: '#f4f2ec', danger: '#161616', hues: ['#d4d2cc', '#c9c7c1', '#dddbd5', '#cfcdc7'] },
];

/** Light/dark partner used when Appearance is Auto. */
const PAIRS: Record<string, string> = { lime: 'lime-night', 'lime-night': 'lime', mono: 'monodark', monodark: 'mono' };

const KIND_HUE: Record<Kind, number> = { video: 0, disk: 1, data: 2, audio: 3, document: 0, archive: 1, image: 2, other: -1 };

export function themeById(id: string): Theme {
  return THEMES.find(theme => theme.id === id) ?? THEMES[0]!;
}

/** The theme actually shown, after applying Auto / Light / Dark. */
export function resolveTheme(id: string, appearance: Appearance, systemDark: boolean): Theme {
  const chosen = themeById(id);
  const wanted = appearance === 'auto' ? (systemDark ? 'dark' : 'light') : appearance;
  if (chosen.mode === wanted) return chosen;
  const partner = PAIRS[chosen.id];
  return partner ? themeById(partner) : chosen;
}

export function kindColor(theme: Theme, kind: Kind): string {
  const own = theme.kinds?.[kind];
  if (own) return own;
  const index = KIND_HUE[kind];
  return index < 0 ? `color-mix(in srgb, ${theme.ink} 10%, ${theme.surface})` : theme.hues[index] ?? theme.surface;
}

export function applyTheme(theme: Theme) {
  const root = document.documentElement;
  const vars: Record<string, string> = {
    '--bg': theme.bg,
    '--surface': theme.surface,
    '--sheet': theme.glass ? theme.surface : (theme.mode === 'light' && theme.group !== 'mono' ? '#fbfaf6' : theme.surface),
    '--ink': theme.ink,
    '--mute': theme.mute,
    '--accent': theme.accent,
    '--on-accent': theme.onAccent,
    '--danger': theme.danger,
    '--danger-ink': theme.dangerInk ?? theme.danger,
    '--wall': theme.wall ?? theme.bg,
    '--mark-filter': theme.group === 'mono' ? 'grayscale(1)' : 'none',
    '--glass-blur': theme.glass ? 'blur(18px) saturate(1.2)' : 'none',
  };
  for (const kind of Object.keys(KIND_HUE) as Kind[]) vars['--k-' + kind] = kindColor(theme, kind);
  for (const [name, value] of Object.entries(vars)) root.style.setProperty(name, value);
  root.dataset.theme = theme.id;
  root.dataset.mode = theme.mode;
  root.dataset.group = theme.group;
  root.dataset.glass = theme.glass ? 'true' : 'false';
  root.style.colorScheme = theme.mode;
  root.style.backgroundColor = theme.bg; // index.html paints a startup colour that would show past short pages
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', theme.bg);
}
