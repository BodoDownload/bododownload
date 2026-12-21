// Drag to select downloads, like a file manager.
// Mouse: drag a box from any empty space or row background; every row it touches is selected.
//   Ctrl, Cmd or Shift adds to the current selection instead of replacing it. Esc cancels.
// Touch: hold a row's select box (or press it while already selecting) and slide up or down;
//   every row between the first one and your finger takes the first row's new state.
// Rows are found by `data-download-id`. The box is drawn fixed to the window so no parent clips it,
// and the page scrolls on its own while the pointer rests near the top or bottom edge.
import type { Action } from 'svelte/action';
import { GESTURE } from '$lib/design/tokens';

export type DragSelectOptions = {
  selected: () => ReadonlySet<string>;
  apply: (ids: Set<string>) => void;
  touch: boolean;
};

const THRESHOLD = 4; // px the mouse moves before a press becomes a box
const SLOP = 8; // px a finger may wander while holding
const EDGE = 56; // px from the window edge where auto-scroll starts
const MAX_SPEED = 18; // px per frame at the very edge
// Presses on these never start a box: they are controls with their own job.
const CONTROLS = 'input, textarea, select, a[href], [contenteditable], .actions, .ib, .cb, form, header, nav, dialog, [role="dialog"], .section-head, .selection-bar, .tip, [data-no-drag-select]';

type Rect = { left: number; top: number; right: number; bottom: number };

/** Rows whose box overlaps the selection box, in page coordinates. Exported for tests. */
export function rowsInBox(rows: readonly { id: string; rect: Rect }[], box: Rect): string[] {
  return rows
    .filter(({ rect }) => rect.left < box.right && rect.right > box.left && rect.top < box.bottom && rect.bottom > box.top)
    .map(({ id }) => id);
}

/** The ids from `from` to `to` (inclusive, either direction) in list order. Exported for tests. */
export function rangeOf(order: readonly string[], from: string, to: string): string[] {
  const a = order.indexOf(from), b = order.indexOf(to);
  if (a < 0 || b < 0) return [];
  return order.slice(Math.min(a, b), Math.max(a, b) + 1);
}

function scroller(): Element {
  return document.scrollingElement ?? document.documentElement;
}

function rows(root: HTMLElement): { id: string; el: HTMLElement }[] {
  return [...root.querySelectorAll<HTMLElement>('[data-download-id]')]
    .filter(el => el.offsetParent !== null)
    .map(el => ({ id: el.dataset.downloadId!, el }));
}

/**
 * Drops the click the browser sends after a drag, swipe or long-press. That click can come a task or
 * two after the pointer is released (touch especially), and by then a sheet or scrim may be under the
 * finger, so it waits for it a little while instead of a single tick.
 */
export function swallowNextClick(waitMs = 350) {
  const swallow = (event: Event) => { event.stopPropagation(); event.preventDefault(); };
  addEventListener('click', swallow, { capture: true, once: true });
  setTimeout(() => removeEventListener('click', swallow, { capture: true }), waitMs);
}

// Scrolls while `speed()` is non-zero and calls `tick` after each step.
function autoScroll(speed: () => number, tick: () => void) {
  let frame = 0;
  const step = () => {
    const dy = speed();
    if (dy) { scroller().scrollBy(0, dy); tick(); }
    frame = requestAnimationFrame(step);
  };
  frame = requestAnimationFrame(step);
  return () => cancelAnimationFrame(frame);
}

function edgeSpeed(y: number): number {
  const h = innerHeight;
  if (y < EDGE) return -Math.ceil(MAX_SPEED * Math.min(1, (EDGE - y) / EDGE));
  if (y > h - EDGE) return Math.ceil(MAX_SPEED * Math.min(1, (y - (h - EDGE)) / EDGE));
  return 0;
}

function mouseBox(root: HTMLElement, options: () => DragSelectOptions, start: PointerEvent) {
  const sx = start.clientX + scrollX, sy = start.clientY + scrollY;
  const base = start.ctrlKey || start.metaKey || start.shiftKey ? new Set(options().selected()) : new Set<string>();
  const before = new Set(options().selected());
  let box: HTMLDivElement | null = null;
  let x = start.clientX, y = start.clientY;
  let stop = () => {};

  const update = () => {
    const px = x + scrollX, py = y + scrollY;
    const page = { left: Math.min(sx, px), top: Math.min(sy, py), right: Math.max(sx, px), bottom: Math.max(sy, py) };
    if (!box) {
      box = document.createElement('div');
      box.className = 'drag-box';
      document.body.append(box);
      requestAnimationFrame(() => box?.classList.add('on'));
    }
    Object.assign(box.style, {
      left: `${page.left - scrollX}px`, top: `${page.top - scrollY}px`,
      width: `${page.right - page.left}px`, height: `${page.bottom - page.top}px`,
    });
    const hit = rowsInBox(rows(root).map(({ id, el }) => {
      const r = el.getBoundingClientRect();
      return { id, rect: { left: r.left + scrollX, top: r.top + scrollY, right: r.right + scrollX, bottom: r.bottom + scrollY } };
    }), page);
    options().apply(new Set([...base, ...hit]));
  };

  const move = (event: PointerEvent) => {
    x = event.clientX; y = event.clientY;
    if (!box && Math.hypot(x - start.clientX, y - start.clientY) < THRESHOLD) return;
    if (!box) {
      root.setPointerCapture?.(start.pointerId);
      document.documentElement.classList.add('drag-selecting');
      stop = autoScroll(() => edgeSpeed(y), update);
    }
    update();
  };
  const finish = (cancel: boolean) => {
    removeEventListener('pointermove', move);
    removeEventListener('pointerup', up);
    removeEventListener('pointercancel', cancelled);
    removeEventListener('keydown', key, true);
    stop();
    document.documentElement.classList.remove('drag-selecting');
    if (!box) return;
    swallowNextClick();
    if (cancel) options().apply(before);
    const gone = box;
    gone.classList.remove('on');
    setTimeout(() => gone.remove(), 160);
  };
  const up = () => finish(false);
  const cancelled = () => finish(true);
  const key = (event: KeyboardEvent) => {
    if (event.key !== 'Escape' || !box) return;
    event.preventDefault(); event.stopPropagation();
    finish(true);
  };
  addEventListener('pointermove', move);
  addEventListener('pointerup', up);
  addEventListener('pointercancel', cancelled);
  addEventListener('keydown', key, true);
}

function touchRange(root: HTMLElement, options: () => DragSelectOptions, start: PointerEvent, first: string, immediate: boolean) {
  const before = new Set(options().selected());
  const value = !before.has(first);
  let active = false;
  let y = start.clientY;
  let last = first;
  let stop = () => {};

  const update = () => {
    const list = rows(root);
    // The row under the finger, by height only, so a thumb drifting sideways still counts.
    const under = list.find(({ el }) => { const r = el.getBoundingClientRect(); return y >= r.top && y < r.bottom; });
    if (under) last = under.id;
    const next = new Set(before);
    for (const id of rangeOf(list.map(row => row.id), first, last)) {
      if (value) next.add(id);
      else next.delete(id);
    }
    options().apply(next);
  };
  const begin = () => {
    if (active) return;
    active = true;
    clearTimeout(hold);
    navigator.vibrate?.(8);
    document.documentElement.classList.add('drag-selecting');
    stop = autoScroll(() => edgeSpeed(y), update);
    update();
  };
  const hold = setTimeout(begin, GESTURE.long_press_ms);

  // Scrolling must stop while the finger selects; only a cancelable touchmove can stop it.
  const touchmove = (event: TouchEvent) => { if (active && event.cancelable) event.preventDefault(); };
  const move = (event: PointerEvent) => {
    if (event.pointerId !== start.pointerId) return;
    y = event.clientY;
    const far = Math.abs(event.clientX - start.clientX) > SLOP || Math.abs(y - start.clientY) > SLOP;
    if (!active && far) {
      // While already selecting, sliding off a select box selects straight away; otherwise it scrolls.
      if (immediate && Math.abs(y - start.clientY) >= Math.abs(event.clientX - start.clientX)) begin();
      else return finish();
    }
    if (active) update();
  };
  const finish = () => {
    clearTimeout(hold);
    removeEventListener('pointermove', move);
    removeEventListener('pointerup', finish);
    removeEventListener('pointercancel', finish);
    removeEventListener('touchmove', touchmove);
    stop();
    document.documentElement.classList.remove('drag-selecting');
    if (active) swallowNextClick();
  };
  addEventListener('touchmove', touchmove, { passive: false });
  addEventListener('pointermove', move);
  addEventListener('pointerup', finish);
  addEventListener('pointercancel', finish);
}

export const dragSelect: Action<HTMLElement, DragSelectOptions> = (root, initial) => {
  let current = initial;
  const options = () => current;

  const down = (event: PointerEvent) => {
    if (!event.isPrimary || event.button !== 0) return;
    const target = event.target as Element | null;
    if (!target || !root.contains(target)) return;
    if (event.pointerType === 'mouse' && !current.touch) {
      if (target.closest(CONTROLS)) return;
      // A row's own name button may start a box; any other button keeps its click.
      const button = target.closest('button');
      if (button && !button.closest('[data-download-id]')) return;
      mouseBox(root, options, event);
      return;
    }
    if (event.pointerType === 'mouse' || !current.touch) return;
    const tile = target.closest('.tile');
    const row = tile?.closest<HTMLElement>('[data-download-id]');
    if (!tile || !row) return;
    touchRange(root, options, event, row.dataset.downloadId!, current.selected().size > 0);
  };

  root.addEventListener('pointerdown', down);
  return {
    update(next) { current = next; },
    destroy() { root.removeEventListener('pointerdown', down); },
  };
};
