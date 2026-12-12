<!--
  Segmented control: a radio group drawn as one pill. Arrow keys move the choice, and only the
  chosen segment is in the tab order. `after` adds a custom last segment (such as a field).
-->
<script lang="ts" generics="T">
  import type { Component, Snippet } from 'svelte';

  type Option = { value: T; label?: string; icon?: Component<{ size?: number }>; ariaLabel?: string; title?: string };

  let { options, value, onchange, label, labelledby, iconSize = 16, class: className, after }: {
    options: Option[];
    value: T | undefined;
    onchange: (value: T) => void;
    label?: string;
    labelledby?: string;
    iconSize?: number;
    class?: string;
    after?: Snippet;
  } = $props();

  let focusIndex = $derived(Math.max(0, options.findIndex(option => option.value === value)));

  function onkeydown(event: KeyboardEvent) {
    const step = event.key === 'ArrowRight' || event.key === 'ArrowDown' ? 1 : event.key === 'ArrowLeft' || event.key === 'ArrowUp' ? -1 : 0;
    const group = event.currentTarget as HTMLElement;
    const radios = [...group.querySelectorAll<HTMLButtonElement>(':scope > button[role="radio"]:not(:disabled)')];
    const at = radios.indexOf(event.target as HTMLButtonElement);
    if (!step || at < 0) return;
    event.preventDefault();
    const next = radios[(at + step + radios.length) % radios.length];
    next?.focus();
    next?.click();
  }
</script>

<div class={['seg', className]} role="radiogroup" aria-label={label} aria-labelledby={labelledby} tabindex="-1" {onkeydown}>
  {#each options as option, index (option.value)}
    <button type="button" role="radio" aria-checked={option.value === value} aria-label={option.ariaLabel} title={option.title}
      tabindex={index === focusIndex ? 0 : -1} onclick={() => onchange(option.value)}>
      {#if option.icon}<option.icon size={iconSize} />{/if}{#if option.label}<span>{option.label}</span>{/if}
    </button>
  {/each}
  {@render after?.()}
</div>

<style>
  .seg { display: flex; gap: 2px; padding: 3px; border-radius: var(--r-md); background: var(--fill); }
  .seg:focus { outline: none; }
  .seg > :global(button), .seg > :global(label) { flex: 1 1 0; min-width: 0; height: 32px; border-radius: var(--r-sm); display: flex; align-items: center; justify-content: center; gap: 6px; font-size: 13px; font-weight: 600; color: var(--ink-2); transition: background-color 120ms ease, color 120ms ease; }
  .seg > :global([aria-checked='true']), .seg > :global([data-on='true']) { background: var(--surface); color: var(--ink); box-shadow: 0 1px 2px color-mix(in srgb, #000 14%, transparent); }
  .seg span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
</style>
