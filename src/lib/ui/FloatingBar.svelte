<!--
  Toolbar that floats over the bottom of the screen on dark chrome (the selection bar).
  Put IconButtons with variant="on-chrome" inside.
-->
<script lang="ts">
  import type { Snippet } from 'svelte';

  let { label, children }: { label: string; children: Snippet } = $props();
</script>

<div class="bar on-dark" role="toolbar" aria-label={label}>{@render children()}</div>

<style>
  .bar { position: fixed; z-index: 68; left: 50%; bottom: 28px; transform: translateX(-50%); height: 56px; padding: 0 var(--space-2); border-radius: 28px; background: var(--chrome); color: var(--on-chrome); display: flex; align-items: center; gap: var(--space-1); box-shadow: var(--e3); transition: transform var(--dur-toast) ease, opacity var(--dur-toast) ease; }
  @starting-style { .bar { transform: translate(-50%, 140%); opacity: 0; } }
  @media (prefers-reduced-motion: reduce) { .bar { transition: opacity 150ms ease; } }
</style>
