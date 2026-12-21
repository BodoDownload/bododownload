<script lang="ts" module>
  import type { Component } from 'svelte';
  export type SwipeAction = { label: string; icon: Component<{ size?: number }>; run: () => void };
</script>

<script lang="ts">
  // Phone row gestures (design/README.md › Gestures):
  // swipe right reveals the hidden action, swipe left reveals the destructive one.
  // Partial swipe opens to 84 px; past 55 % of the width, or a flick > 0.6 px/ms past 30 %, runs it.
  // Long-press (500 ms) opens the action sheet. Vertical drags scroll. A row can be caught mid-settle.
  import type { Snippet } from 'svelte';
  import { prefersReducedMotion } from '$lib/format/flow';
  import { DURATION, GESTURE } from '$lib/design/tokens';
  import { swallowNextClick } from '$lib/ui/dragSelect';

  let { lead, trail, onLongPress, children }: {
    lead?: SwipeAction;
    trail?: SwipeAction;
    onLongPress: () => void;
    children: Snippet;
  } = $props();

  const OPEN = GESTURE.swipe_open_px, FULL = GESTURE.swipe_full_ratio, FLING = GESTURE.swipe_fling_px_per_ms;
  const FLING_MIN = GESTURE.swipe_fling_min_ratio, HOLD = GESTURE.long_press_ms;
  const SLOP = 8; // px a finger may wander before a press becomes a drag
  let box = $state<HTMLDivElement>();
  let dx = $state(0);
  let dragging = $state(false);
  let settle = $state(false);
  let armed = $state(false);

  function content() { return box?.querySelector<HTMLElement>(':scope > .row'); }

  function setX(value: number, animate: boolean, velocity = 0) {
    const row = content();
    if (!row) return;
    // Released while moving toward where it settles: leave at the finger's speed (the drawer curve
    // starts at 2.25× its average), never slower than the usual settle.
    const toward = velocity && Math.sign(velocity) === Math.sign(value - dx) ? (2.25 * Math.abs(value - dx)) / Math.abs(velocity) : Infinity;
    const ms = prefersReducedMotion() ? DURATION.fade : Math.max(DURATION.fade, Math.min(DURATION.row_move, toward));
    dx = value;
    row.style.transition = animate ? `transform ${ms}ms var(--ease-drawer)` : 'none';
    row.style.transform = value ? `translateX(${value}px)` : '';
    // Its own layer only while it's off rest: on every row it cost 120 layers in a long queue.
    row.style.willChange = value ? 'transform' : '';
  }

  function damp(value: number, limit: number) {
    // Rubber-band past the available action: movement slows the further you pull.
    const sign = Math.sign(value), abs = Math.abs(value);
    return abs <= limit ? value : sign * (limit + Math.pow(abs - limit, GESTURE.overdrag_exponent));
  }

  function down(event: PointerEvent) {
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    if (dragging || !event.isPrimary) return; // one finger drives the row; a second is ignored
    const row = content();
    if (!row) return;
    // A swipe may start on the row's buttons (that's where a thumb lands); a long-press there may not.
    // Holding the select box drag-selects rows instead (src/lib/ui/dragSelect.ts).
    const onControl = !!(event.target as HTMLElement).closest('.actions, .cb, .tile');
    const width = row.offsetWidth;
    // Caught while it settles: hold it where it is now, not where it was heading.
    const shown = getComputedStyle(row).transform;
    const at = shown === 'none' ? 0 : new DOMMatrixReadOnly(shown).m41;
    if (at !== dx) setX(at, false);
    const start = { x: event.clientX, y: event.clientY, base: at };
    let mode: 'pending' | 'swipe' | 'scroll' = 'pending';
    let lastX = event.clientX, lastT = performance.now(), velocity = 0;
    let held = false;
    const hold = setTimeout(() => {
      if (mode !== 'pending' || onControl) return;
      held = true;
      navigator.vibrate?.(8);
      onLongPress();
    }, HOLD);

    const move = (ev: PointerEvent) => {
      if (ev.pointerId !== event.pointerId) return;
      const mx = ev.clientX - start.x, my = ev.clientY - start.y;
      if (mode === 'pending') {
        if (Math.abs(mx) < SLOP && Math.abs(my) < SLOP) return;
        clearTimeout(hold);
        if (held) return;
        mode = Math.abs(mx) > Math.abs(my) ? 'swipe' : 'scroll';
        if (mode === 'swipe') { dragging = true; row.setPointerCapture(ev.pointerId); }
      }
      if (mode !== 'swipe') return;
      const now = performance.now();
      velocity = (ev.clientX - lastX) / Math.max(1, now - lastT);
      lastX = ev.clientX; lastT = now;
      let next = start.base + mx;
      if (next > 0 && !lead) next = damp(next, 0) * 0.5;
      if (next < 0 && !trail) next = damp(next, 0) * 0.5;
      next = damp(next, width * 0.8);
      const wasArmed = armed;
      armed = Math.abs(next) > width * FULL;
      if (armed && !wasArmed) navigator.vibrate?.(6);
      setX(next, false);
    };

    const up = (ev: PointerEvent) => {
      if (ev.pointerId !== event.pointerId) return;
      clearTimeout(hold);
      removeEventListener('pointermove', move);
      removeEventListener('pointerup', up);
      removeEventListener('pointercancel', up);
      // The row's click must not fire after a swipe or a long-press.
      if (mode === 'swipe' || held) {
        swallowNextClick();
      }
      if (mode !== 'swipe') return;
      dragging = false;
      const action = dx > 0 ? lead : dx < 0 ? trail : undefined;
      const fling = Math.abs(velocity) > FLING && Math.sign(velocity) === Math.sign(dx) && Math.abs(dx) > width * FLING_MIN;
      armed = false;
      if (action && (Math.abs(dx) > width * FULL || fling)) {
        setX(0, true);
        action.run();
      } else if (action && Math.abs(dx) > OPEN * 0.55) {
        setX(Math.sign(dx) * OPEN, true, velocity);
        settle = true;
      } else {
        setX(0, true, velocity);
        settle = false;
      }
    };
    addEventListener('pointermove', move);
    addEventListener('pointerup', up);
    addEventListener('pointercancel', up);
  }


  export function close() { setX(0, true); settle = false; }

  function runOpen(action: SwipeAction | undefined) {
    close();
    action?.run();
  }

  $effect(() => {
    if (!settle) return;
    const away = (event: PointerEvent) => { if (!box?.querySelector('.under')?.contains(event.target as Node)) close(); };
    addEventListener('pointerdown', away, true);
    return () => removeEventListener('pointerdown', away, true);
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="swipe" bind:this={box} onpointerdown={down} oncontextmenu={(event) => event.preventDefault()}>
  {#if dx !== 0}
    <div class="under" aria-hidden={!settle}>
      {#if dx > 0 && lead}
        <button type="button" class="act lead" class:armed onclick={() => runOpen(lead)} tabindex={settle ? 0 : -1}>
          <i><lead.icon size={22} /></i>{lead.label}
        </button>
      {/if}
      {#if dx < 0 && trail}
        <button type="button" class="act trail" class:armed onclick={() => runOpen(trail)} tabindex={settle ? 0 : -1}>
          <i><trail.icon size={22} /></i>{trail.label}
        </button>
      {/if}
    </div>
  {/if}
  {@render children()}
</div>
