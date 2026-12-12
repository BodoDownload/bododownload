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
    class?: string;
    children: Snippet;
  };

  let { variant = 'default', size = 'md', class: className, children, ...rest }: Props = $props();
</script>

<button type="button" {...rest} class={['btn', variant, size, className]}>{@render children()}</button>

<style>
  .btn { height: 40px; padding: 0 18px; border-radius: 20px; font-weight: 600; font-size: 14px; display: inline-flex; align-items: center; justify-content: center; gap: 8px; background: var(--fill); transition: transform 120ms var(--ease-out); }
  .btn:active:not(:disabled) { transform: scale(0.97); }
  .sm { height: 36px; }
  .field { height: 46px; }
  .xl { height: 52px; border-radius: 26px; }
  .primary { background: var(--chrome); color: var(--on-chrome); }
  .accent { background: var(--accent); color: var(--on-accent); }
  .danger { background: var(--danger); color: #fff; }
  :global(:root[data-group='mono']) .danger { color: var(--bg); }
  .on-chrome { background: color-mix(in srgb, var(--on-chrome) 14%, transparent); color: inherit; }
</style>
