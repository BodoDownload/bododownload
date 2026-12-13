<!--
  Pill button with text (and optionally a leading icon).
  primary: the one main action in a dialog. on-chrome: inside dark chrome such as the toast.
-->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';

  type Props = Omit<HTMLButtonAttributes, 'class' | 'children'> & {
    variant?: 'default' | 'primary' | 'accent' | 'danger' | 'on-chrome';
    /** sm 36 px · md 40 px · field 46 px (next to a text field) · xl 52 px (full-width phone action) */
    size?: 'sm' | 'md' | 'field' | 'xl';
    /** Fill the row (phone footers, full-width actions). */
    wide?: boolean;
    class?: string;
    children: Snippet;
  };

  let { variant = 'default', size = 'md', wide = false, class: className, children, ...rest }: Props = $props();
</script>

<button type="button" {...rest} class={['btn', className]} data-variant={variant} data-size={size} class:wide>{@render children()}</button>

<style>
  .btn { height: 40px; padding: 0 18px; border-radius: var(--r-full); font-weight: 600; font-size: 14px; display: inline-flex; align-items: center; justify-content: center; gap: var(--space-2); background: var(--fill); transition: transform var(--dur-press) var(--ease-out); }
  .btn:active:not(:disabled) { transform: scale(0.97); }
  [data-size='sm'] { height: 36px; }
  [data-size='field'] { height: 46px; }
  [data-size='xl'] { height: 52px; }
  .wide { flex: 1 1 auto; width: 100%; }
  /* Ink, not --chrome: dark themes dim chrome for toasts, which made the main action look secondary. */
  [data-variant='primary'] { background: var(--ink); color: var(--bg); }
  [data-variant='accent'] { background: var(--accent); color: var(--on-accent); }
  [data-variant='danger'] { background: var(--danger); color: var(--on-danger); }
  [data-variant='on-chrome'] { background: color-mix(in srgb, var(--on-chrome) 14%, transparent); color: inherit; }
</style>
