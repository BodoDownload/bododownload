<!--
  Round icon-only button. Every icon button has an accessible label; on Mac the label (or `tip`)
  also shows as a tooltip after a short delay. `as="span"` draws the same disc as decoration
  inside a larger control (the phone action sheet), with no label of its own.
-->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';

  type Look = {
    /** overlay: translucent dark disc over a camera or image. on-chrome: inside dark chrome such as a FloatingBar. */
    variant?: 'plain' | 'soft' | 'chrome' | 'accent' | 'danger' | 'overlay' | 'on-chrome' | 'on-chrome-danger';
    /** md 36 px · lg 44 px · xl 48 px */
    size?: 'md' | 'lg' | 'xl'; class?: string; children: Snippet };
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
  <span class={['ib', className]} data-variant={variant} data-size={size} aria-hidden="true">{@render children()}</span>
{:else}
  <button type="button" {...rest} class={['ib', className]} data-variant={variant} data-size={size} aria-label={label} data-tip={tip === false ? undefined : (tip ?? label)}>
    {@render children()}
  </button>
{/if}

<style>
  .ib { width: 36px; height: 36px; border-radius: var(--r-full); display: inline-flex; align-items: center; justify-content: center; flex: none; color: var(--ink); transition: background-color var(--dur-press) ease, transform var(--dur-press) var(--ease-out); }
  span.ib { pointer-events: none; }
  .ib:active:not(:disabled) { transform: scale(0.95); }
  [data-size='lg'] { width: 44px; height: 44px; }
  [data-size='xl'] { width: 48px; height: 48px; }
  [data-variant='soft'] { background: var(--fill); }
  [data-variant='chrome'] { background: var(--chrome); color: var(--on-chrome); }
  [data-variant='accent'] { background: var(--accent); color: var(--on-accent); }
  [data-variant='danger'] { background: var(--danger-tint); color: var(--danger-ink); }
  [data-variant='on-chrome'], [data-variant='on-chrome-danger'] { color: inherit; }
  [data-variant='on-chrome-danger'] { color: color-mix(in srgb, var(--danger) 80%, var(--on-chrome)); }
  :global([data-group='mono']) [data-variant='on-chrome-danger'] { color: var(--on-chrome); }
  [data-variant='overlay'] { background: color-mix(in srgb, #000 50%, transparent); color: #fff; }
  @media (hover: hover) and (pointer: fine) {
    [data-variant='plain']:hover:not(:disabled), [data-variant='soft']:hover:not(:disabled) { background: var(--fill-2); }
    [data-variant^='on-chrome']:hover:not(:disabled) { background: color-mix(in srgb, var(--on-chrome) 12%, transparent); }
  }
</style>
