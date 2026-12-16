<!--
  Toolbar that floats over the bottom of the screen on dark chrome (the selection bar).
  Put IconButtons with variant="on-chrome" inside. Rises in and sinks out like the toast.
-->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import { rise } from './motion';

  let { label, children }: { label: string; children: Snippet } = $props();
</script>

<div class="bar on-dark" role="toolbar" aria-label={label} transition:rise|global={{ x: '-50%' }}>{@render children()}</div>

<style>
  .bar { position: fixed; z-index: 68; left: 50%; bottom: 28px; transform: translateX(-50%); height: 56px; padding: 0 var(--space-2); border-radius: 28px; background: var(--chrome); color: var(--on-chrome); display: flex; align-items: center; gap: var(--space-1); box-shadow: var(--e3); }
</style>
