<!--
  Round checkbox with three states. Pass `label` and `onToggle` for a real control;
  without them it is a visual indicator inside a larger button (section header, selection bar).
-->
<script lang="ts">
  import { IconCheck, IconMinus } from '$lib/icons';

  let { checked, size = 'sm', label, onToggle, class: className }: {
    checked: boolean | 'mixed';
    /** sm 18 px · md 22 px */
    size?: 'sm' | 'md';
    label?: string;
    onToggle?: (event: MouseEvent) => void;
    class?: string;
  } = $props();

  let icon = $derived(size === 'md' ? 14 : 12);
</script>

{#snippet mark()}
  {#if checked === true}<IconCheck size={icon} stroke={3} />{:else if checked === 'mixed'}<IconMinus size={icon} stroke={3} />{/if}
{/snippet}

{#if onToggle}
  <button type="button" class={['cb', className]} data-size={size} class:on={checked === true} class:mix={checked === 'mixed'}
    role="checkbox" aria-checked={checked} aria-label={label}
    onclick={(event) => { event.stopPropagation(); onToggle(event); }}>{@render mark()}</button>
{:else}
  <span class={['cb', className]} data-size={size} class:on={checked === true} class:mix={checked === 'mixed'} aria-hidden="true">{@render mark()}</span>
{/if}

<style>
  .cb { width: 18px; height: 18px; border-radius: var(--r-full); flex: none; display: inline-flex; align-items: center; justify-content: center; box-shadow: inset 0 0 0 1.75px color-mix(in srgb, var(--ink) 45%, transparent); color: var(--on-accent); transition: background-color var(--dur-press) ease, box-shadow var(--dur-press) ease; }
  [data-size='md'] { width: 22px; height: 22px; }
  .on, .mix { background: var(--accent); box-shadow: none; }
  /* On dark chrome (the selection bar) the ring and fill follow the chrome colours. */
  :global(.on-dark) .cb:not(.on, .mix) { box-shadow: inset 0 0 0 1.75px color-mix(in srgb, var(--on-chrome) 55%, transparent); }
  :global([data-group='mono'] .on-dark) .cb:is(.on, .mix) { background: var(--on-chrome); color: var(--chrome); }
  :global([data-group='mono'] .on-dark) .cb:not(.on, .mix) { box-shadow: inset 0 0 0 1.5px var(--on-chrome); }
</style>
