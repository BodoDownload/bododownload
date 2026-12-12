// Runtime theming. Theme values live in design/tokens.json; scripts/design/tokens.mjs turns them
// into tokens.ts (data) and tokens.css (defaults). flow.css derives the remaining roles
// (ink-2, line, fill, danger tint) with color-mix, so every theme stays consistent.
import { GLASS_BLUR, THEMES, THEME_PAIRS, type Kind, type Theme } from './tokens';

export { THEMES, type Kind, type Theme } from './tokens';
export type Appearance = 'auto' | 'light' | 'dark';

export function themeById(id: string): Theme {
  return THEMES.find(theme => theme.id === id) ?? THEMES[0]!;
}

/** The theme actually shown, after applying Auto / Light / Dark. */
export function resolveTheme(id: string, appearance: Appearance, systemDark: boolean): Theme {
  const chosen = themeById(id);
  const wanted = appearance === 'auto' ? (systemDark ? 'dark' : 'light') : appearance;
  if (chosen.mode === wanted) return chosen;
  const partner = THEME_PAIRS[chosen.id];
  return partner ? themeById(partner) : chosen;
}

export function applyTheme(theme: Theme) {
  const root = document.documentElement;
  const vars: Record<string, string> = {
    '--wall': theme.wall,
    '--mark-filter': theme.group === 'mono' ? 'grayscale(1)' : 'none',
    '--glass-blur': theme.glass ? GLASS_BLUR : 'none',
  };
  for (const [role, value] of Object.entries(theme.color)) vars['--' + role] = value;
  for (const [kind, value] of Object.entries(theme.kinds) as [Kind, string][]) vars['--k-' + kind] = value;
  for (const [name, value] of Object.entries(vars)) root.style.setProperty(name, value);
  root.dataset.theme = theme.id;
  root.dataset.mode = theme.mode;
  root.dataset.group = theme.group;
  root.dataset.glass = theme.glass ? 'true' : 'false';
  root.style.colorScheme = theme.mode;
  root.style.backgroundColor = theme.color.bg; // index.html paints a startup colour that would show past short pages
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', theme.color.bg);
}
