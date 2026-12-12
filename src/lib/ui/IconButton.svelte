<!--
  Round icon-only button. Every icon button has an accessible label; on Mac the label (or `tip`)
  also shows as a tooltip after a short delay. `as="span"` draws the same disc as decoration
  inside a larger control (the phone action sheet), with no label of its own.
-->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';

  type Look = { variant?: 'plain' | 'soft' | 'chrome' | 'accent' | 'danger'; size?: 'md' | 'lg'; class?: string; children: Snippet };
  type AsButton = Look & Omit<HTMLButtonAttributes, 'aria-label' | 'class' | 'children'> & {
    as?: 'button';
    /** Accessible name, read by screen readers. */
    label: string;
    /** Tooltip text; defaults to `label`. `false` shows none (phone-only controls). */
    tip?: string | false;
  };
  type AsDisc = Look & { as: 'span'; label?: never; tip?: never };

  let { as = 'button', label, tip, variant = 'plain', size = 'md', class: className, children, ...rest }: AsButton | AsDisc = $props();
</script>

{#if as === 'span'}
  <span class={['ib', variant, size, className]} aria-hidden="true">{@render children()}</span>
{:else}
  <button type="button" {...rest} class={['ib', variant, size, className]} aria-label={label} data-tip={tip === false ? undefined : (tip ?? label)}>
    {@render children()}
  </button>
{/if}

<style>
  .ib { width: 36px; height: 36px; border-radius: 18px; display: inline-flex; align-items: center; justify-content: center; flex: none; color: var(--ink); transition: background-color 120ms ease, transform 120ms var(--ease-out); }
  .ib:active:not(:disabled) { transform: scale(0.95); }
  .lg { width: 44px; height: 44px; border-radius: 22px; }
  .soft { background: var(--fill); }
  .chrome { background: var(--chrome); color: var(--on-chrome); }
  .accent { background: var(--accent); color: var(--on-accent); }
  .danger { background: var(--danger-tint); color: var(--danger-ink); }
  @media (hover: hover) and (pointer: fine) {
    .plain:hover:not(:disabled), .soft:hover:not(:disabled) { background: var(--fill-2); }
  }
</style>
