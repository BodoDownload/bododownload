<!-- Toggle chip for filters. `strong` is the "All" chip: solid when on, instead of outlined. -->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';

  let { pressed, strong = false, tip, children, ...rest }: Omit<HTMLButtonAttributes, 'children' | 'class'> & {
    pressed: boolean;
    strong?: boolean;
    tip?: string;
    children: Snippet;
  } = $props();
</script>

<button type="button" {...rest} class="chip" class:strong aria-pressed={pressed} data-tip={tip}>{@render children()}</button>

<style>
  .chip { height: 34px; padding: 0 var(--space-3); border-radius: var(--r-full); font-size: 13px; font-weight: 600; background: var(--fill); display: inline-flex; align-items: center; gap: 6px; white-space: nowrap; flex: none; transition: background-color var(--dur-press) ease, box-shadow var(--dur-press) ease; }
  .chip[aria-pressed='true'] { box-shadow: inset 0 0 0 2px var(--ink); }
  .strong[aria-pressed='true'] { background: var(--chrome); color: var(--on-chrome); box-shadow: none; }
</style>
