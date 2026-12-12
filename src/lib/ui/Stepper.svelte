<!--
  Number stepper with a typeable field. Typing commits on Enter, blur or when the stepper goes
  away; out-of-range input is clamped and the field flashes so the change is visible.
-->
<script lang="ts">
  import { onDestroy } from 'svelte';
  import { IconMinus, IconPlus } from '$lib/icons';

  let { value, min, max, onchange, label, lessLabel, moreLabel, title, class: className }: {
    value: number;
    min: number;
    max: number;
    onchange: (value: number) => void;
    /** Accessible name of the field. */
    label: string;
    lessLabel: string;
    moreLabel: string;
    /** Short text shown inside the stepper, before the minus button. */
    title?: string;
    class?: string;
  } = $props();

  let draft = $state('');
  let flash = $state(false);
  $effect(() => { draft = String(value); });

  function set(next: number) {
    const clamped = Math.min(max, Math.max(min, next));
    if (clamped !== value) onchange(clamped);
  }

  function commit() {
    const typed = Number.parseInt(draft, 10);
    const clamped = Number.isFinite(typed) ? Math.min(max, Math.max(min, typed)) : value;
    if (clamped !== typed) { flash = false; requestAnimationFrame(() => (flash = true)); }
    draft = String(clamped);
    if (clamped !== value) onchange(clamped);
  }

  onDestroy(() => { if (draft !== String(value)) commit(); });
</script>

<span class={['step', className]} class:flash class:titled={!!title} role="group" aria-label={title ? label : undefined}>
  {#if title}<span class="title">{title}</span>{/if}
  <button type="button" aria-label={lessLabel} disabled={value <= min} onclick={() => set(value - 1)}><IconMinus size={16} /></button>
  <input type="text" inputmode="numeric" aria-label={label} bind:value={draft}
    onblur={commit} onkeydown={(event) => { if (event.key === 'Enter') { event.preventDefault(); commit(); } }}>
  <button type="button" aria-label={moreLabel} disabled={value >= max} onclick={() => set(value + 1)}><IconPlus size={16} /></button>
</span>

<style>
  .step { display: inline-flex; align-items: center; gap: var(--space-0); height: 34px; padding: 0 3px; border-radius: var(--r-full); background: var(--fill); font-weight: 600; }
  .titled { height: 36px; padding-left: var(--space-3); }
  .title { font-size: 13px; font-weight: 500; color: var(--ink-2); margin-right: var(--space-1); }
  button { width: 28px; height: 28px; border-radius: var(--r-full); display: flex; align-items: center; justify-content: center; }
  input { width: 34px; border: 0; background: transparent; text-align: center; font-weight: 600; font-variant-numeric: tabular-nums; padding: 0; }
  input:focus { outline: none; }
  .step:focus-within { box-shadow: inset 0 0 0 2px var(--ink); }
  .flash { animation: flash 420ms var(--ease-out); }
  @keyframes flash { 30% { box-shadow: inset 0 0 0 2px var(--danger); } }
</style>
