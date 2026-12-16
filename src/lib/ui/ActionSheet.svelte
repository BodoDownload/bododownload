<!--
  Bottom sheet of actions for one item on phones. Fill it with SheetAction buttons.
  Drag it down to dismiss (design/README.md › Gestures): past 30 % of its height or a flick faster
  than 0.11 px/ms. It follows the finger 1:1, resists being pulled up, can be caught mid-settle,
  and leaves from wherever the finger let go.
-->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { TransitionConfig } from 'svelte/transition';
  import { DURATION, GESTURE } from '$lib/design/tokens';
  import { prefersReducedMotion } from '$lib/format/flow';
  import { easeDrawer, easeOut } from './motion';
  import { swallowNextClick } from './dragSelect';

  let { title, onClose, children }: { title: string; onClose: () => void; children: Snippet } = $props();

  const SLOP = 8; // px a finger may move before a tap on an action becomes a drag
  let sheet = $state<HTMLDivElement>();
  let scrim = $state<HTMLDivElement>();
  let fling = 0; // px/ms the finger was moving when it let go, so the exit leaves at that speed

  function offsetNow(): number {
    if (!sheet) return 0;
    const transform = getComputedStyle(sheet).transform;
    return transform === 'none' ? 0 : new DOMMatrixReadOnly(transform).m42;
  }

  function place(y: number, settle: boolean) {
    if (!sheet || !scrim) return;
    const ms = prefersReducedMotion() ? DURATION.fade : DURATION.sheet;
    sheet.style.transition = settle ? `transform ${ms}ms var(--ease-drawer)` : 'none';
    scrim.style.transition = settle ? `opacity ${ms}ms var(--ease-drawer)` : 'none';
    sheet.style.transform = y ? `translateY(${y}px)` : '';
    scrim.style.opacity = y > 0 ? String(Math.max(0, 1 - y / sheet.offsetHeight)) : '';
  }

  function down(event: PointerEvent) {
    // One finger drives the sheet; a second one is ignored.
    if (!sheet || !event.isPrimary || (event.pointerType === 'mouse' && event.button !== 0)) return;
    const start = { x: event.clientX, y: event.clientY, base: offsetNow() };
    let dragging = false;
    let lastY = event.clientY, lastT = performance.now(), velocity = 0;
    if (start.base) place(start.base, false); // caught mid-settle: hold it where it is

    const move = (ev: PointerEvent) => {
      if (ev.pointerId !== event.pointerId) return;
      const dy = ev.clientY - start.y;
      if (!dragging) {
        if (Math.abs(dy) < SLOP || Math.abs(dy) < Math.abs(ev.clientX - start.x)) return;
        dragging = true;
        sheet?.setPointerCapture(ev.pointerId);
      }
      const now = performance.now();
      velocity = (ev.clientY - lastY) / Math.max(1, now - lastT);
      lastY = ev.clientY; lastT = now;
      const y = start.base + dy;
      // Pulling up past rest resists: real things slow before they stop.
      place(y >= 0 ? y : -Math.pow(-y, GESTURE.overdrag_exponent), false);
    };

    const up = (ev: PointerEvent) => {
      if (ev.pointerId !== event.pointerId) return;
      removeEventListener('pointermove', move);
      removeEventListener('pointerup', up);
      removeEventListener('pointercancel', up);
      if (!dragging) { if (start.base) place(0, true); return; }
      // The action under the finger must not run after a drag.
      swallowNextClick();
      const y = offsetNow();
      const height = sheet?.offsetHeight ?? 1;
      if (y > height * GESTURE.sheet_dismiss_ratio || (velocity > GESTURE.sheet_fling_px_per_ms && y > 0)) { fling = Math.max(0, velocity); onClose(); }
      else place(0, true);
    };
    addEventListener('pointermove', move);
    addEventListener('pointerup', up);
    addEventListener('pointercancel', up);
  }

  // Enter from below; leave from wherever it is. Reduced motion fades instead.
  function slide(node: HTMLElement): TransitionConfig {
    // Inline transform stays until the animation starts (it overrides it); clearing it here
    // flashed the sheet back to rest for a frame.
    const from = offsetNow();
    node.style.transition = 'none';
    if (prefersReducedMotion()) return { duration: DURATION.fade, css: t => `opacity: ${t}` };
    // A flicked sheet keeps the finger's speed: the drawer curve starts at 2.25× its average speed.
    const rest = node.offsetHeight - from;
    const duration = fling ? Math.min(DURATION.sheet, Math.max(DURATION.fade, (2.25 * rest) / fling)) : DURATION.sheet;
    fling = 0;
    return { duration, easing: easeDrawer, css: (_t, u) => `transform: translateY(calc(${from * (1 - u)}px + ${u * 100}%))` };
  }
  function dim(node: HTMLElement): TransitionConfig {
    const from = node.style.opacity ? Number(node.style.opacity) : 1;
    node.style.transition = 'none';
    return { duration: prefersReducedMotion() ? DURATION.fade : DURATION.modal, easing: easeOut, css: t => `opacity: ${t * from}` };
  }
</script>

<div class="scrim" role="presentation" bind:this={scrim} onclick={onClose} transition:dim|global></div>
<!-- svelte-ignore a11y_no_noninteractive_element_interactions, a11y_interactive_supports_focus -->
<div class="sheet" role="dialog" aria-label={title} bind:this={sheet} onpointerdown={down} transition:slide|global>
  <span class="grab"></span>
  <p class="title">{title}</p>
  <div class="actions">{@render children()}</div>
</div>

<style>
  .scrim { position: fixed; inset: 0; z-index: 70; background: var(--scrim); }
  .sheet { position: fixed; z-index: 71; left: 0; right: 0; bottom: 0; max-height: 92vh; overflow: auto; border-radius: var(--r-2xl) var(--r-2xl) 0 0; background: var(--sheet); box-shadow: var(--e-sheet); padding: var(--space-2) var(--space-5) calc(24px + env(safe-area-inset-bottom)); touch-action: none; }
  .grab { display: block; width: 36px; height: 5px; border-radius: 3px; background: var(--fill-2); margin: 2px auto 14px; }
  .title { font-size: 13px; font-weight: 600; color: var(--mute); text-align: center; margin-bottom: var(--space-4); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .actions { display: grid; grid-auto-flow: column; grid-auto-columns: minmax(0, 1fr); gap: var(--space-3); text-align: center; font-size: 11px; font-weight: 600; }
</style>
