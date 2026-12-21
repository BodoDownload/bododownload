// Shared enter/exit transitions for overlays and lists, built from the motion tokens.
// Use them as `transition:name|global` so a layer animates out when the app removes it, and so
// a reopen part-way through reverses from where it is instead of restarting.
// Reduced motion turns every movement into a short fade (design/README.md › Motion).
// Overlays opened or closed from the keyboard (⌘A, Escape, Enter, ⌘N) appear and go at once:
// keyboard actions are never animated. Lists still move, so you can see where a row went.
import type { TransitionConfig } from 'svelte/transition';
import { DURATION, EASE } from '$lib/design/tokens';

export function prefersReducedMotion() {
  return matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/** CSS cubic-bezier as an easing function, solved by Newton's method with a bisection fallback. */
export function bezier([x1, y1, x2, y2]: readonly [number, number, number, number]): (t: number) => number {
  const cx = 3 * x1, bx = 3 * (x2 - x1) - cx, ax = 1 - cx - bx;
  const cy = 3 * y1, by = 3 * (y2 - y1) - cy, ay = 1 - cy - by;
  const x = (t: number) => ((ax * t + bx) * t + cx) * t;
  const y = (t: number) => ((ay * t + by) * t + cy) * t;
  const dx = (t: number) => (3 * ax * t + 2 * bx) * t + cx;
  return (p: number) => {
    if (p <= 0) return 0;
    if (p >= 1) return 1;
    let t = p;
    for (let i = 0; i < 8; i++) {
      const err = x(t) - p, slope = dx(t);
      if (Math.abs(err) < 1e-5) return y(t);
      if (Math.abs(slope) < 1e-6) break;
      t -= err / slope;
    }
    let lo = 0, hi = 1;
    t = p;
    for (let i = 0; i < 24; i++) {
      if (x(t) < p) lo = t; else hi = t;
      t = (lo + hi) / 2;
    }
    return y(t);
  };
}

export const easeOut = bezier(EASE.out);
export const easeInOut = bezier(EASE['in-out']);
export const easeDrawer = bezier(EASE.drawer);
/** CSS `ease`, used by the toast and the bars that rise with it (Sonner's curve). */
export const easeToast = bezier(EASE.toast);

const fadeOnly = (): TransitionConfig => ({ duration: DURATION.fade, css: t => `opacity: ${t}` });
export const instant: TransitionConfig = { duration: 0 };

// A key pressed in the last moment (and no pointer since) caused this change. <html data-keyed>
// tells CSS-driven layers (the bits-ui dialog) the same thing for two frames.
let keyedAt = -Infinity;
if (typeof window !== 'undefined') {
  const root = document.documentElement;
  addEventListener('keydown', () => {
    keyedAt = performance.now();
    root.dataset.keyed = '';
    requestAnimationFrame(() => requestAnimationFrame(() => { if (!fromKeyboard()) delete root.dataset.keyed; }));
  }, true);
  addEventListener('pointerdown', () => { keyedAt = -Infinity; delete root.dataset.keyed; }, true);
}
/** True while handling a change a key press just caused. */
export function fromKeyboard() {
  return performance.now() - keyedAt < 120;
}

// Switching tabs or between the phone and desktop layouts never animates (design/README.md), but a
// `|global` transition would still play on everything the old view held. hush() makes every
// transition here instant for the two frames of that swap.
let hushed = false;
export function hush() {
  hushed = true;
  requestAnimationFrame(() => requestAnimationFrame(() => { hushed = false; }));
}
const still = () => hushed || fromKeyboard();

/** Scrims and other plain fades. */
export function fade(_: Element, { duration = DURATION.modal }: { duration?: number } = {}): TransitionConfig {
  if (still()) return instant;
  return { duration: prefersReducedMotion() ? DURATION.fade : duration, easing: easeOut, css: t => `opacity: ${t}` };
}

/** A side drawer or a phone page: slides in from the right edge, out the same way. */
export function slideIn(_: Element, { from = 'right', duration = DURATION.drawer }: { from?: 'right' | 'bottom'; duration?: number } = {}): TransitionConfig {
  if (still()) return instant;
  if (prefersReducedMotion()) return fadeOnly();
  const axis = from === 'right' ? 'X' : 'Y';
  return { duration, easing: easeDrawer, css: (_t, u) => `transform: translate${axis}(${u * 100}%)` };
}

/**
 * A menu or popover: scales from its anchor (set transform-origin on the element) and fades.
 * Never from zero: 0.96 is enough to read as "came from there".
 */
export function pop(_: Element, { duration = DURATION.menu, scale = 0.96 }: { duration?: number; scale?: number } = {}): TransitionConfig {
  if (still()) return instant;
  if (prefersReducedMotion()) return fadeOnly();
  return { duration, easing: easeOut, css: (t, u) => `opacity: ${t}; transform: scale(${1 - u * (1 - scale)})` };
}

/**
 * A bar docked at the bottom (toast, selection bar, phone dock): rises from below its own height.
 * `x` keeps a horizontal centring translate the element already uses.
 */
export function rise(_: Element, { duration = DURATION.toast, x = '0' }: { duration?: number; x?: string } = {}): TransitionConfig {
  if (still()) return instant;
  if (prefersReducedMotion()) return fadeOnly();
  return { duration, easing: easeToast, css: (t, u) => `opacity: ${t}; transform: translate(${x}, ${u * 140}%)` };
}

/** A list row arriving or leaving on its own (not moving between sections). */
export function row(_: Element, { duration = DURATION.row_enter }: { duration?: number } = {}): TransitionConfig {
  if (hushed) return instant;
  if (prefersReducedMotion()) return fadeOnly();
  return { duration, easing: easeOut, css: (t, u) => `opacity: ${t}; transform: translateY(${u * 6}px) scale(${1 - u * 0.02})` };
}

/**
 * A row above the list arriving or leaving (a link being read, a file sent to another device):
 * it also opens or closes its height and the list's gap, so the rows below move instead of jumping.
 */
export function collapse(node: HTMLElement, { duration = DURATION.row_enter }: { duration?: number } = {}): TransitionConfig {
  if (hushed) return instant;
  if (prefersReducedMotion()) return fadeOnly();
  const height = node.offsetHeight;
  const gapOf = (element: Element | null) => (element ? parseFloat(getComputedStyle(element).rowGap) || 0 : 0);
  const list = node.parentElement;
  const gap = gapOf(list);
  // The only row: its list comes and goes with it, so the page's gap above the list must ease too.
  const outer = list && list.children.length === 1 ? gapOf(list.parentElement) : 0;
  return {
    duration, easing: easeOut,
    css: (t, u) => `opacity: ${t}; height: ${t * height}px; margin-bottom: ${-u * gap}px; overflow: clip`,
    tick: outer && list ? (_t, u) => { list.style.marginTop = u ? `${-u * outer}px` : ''; } : undefined,
  };
}

/** Resolves once every finite animation on the page has finished, so a layer is really gone. */
export async function motionSettled(): Promise<void> {
  const running = document.getAnimations().filter(animation => {
    const end = animation.effect?.getComputedTiming().endTime;
    return typeof end === 'number' && Number.isFinite(end) && animation.playState === 'running';
  });
  await Promise.allSettled(running.map(animation => animation.finished));
}
