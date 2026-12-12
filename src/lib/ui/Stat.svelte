<!-- A small read-only figure with an icon, such as speed or time left. `tip` names it on hover. -->
<script lang="ts">
  import type { Snippet } from 'svelte';

  let { tip, children }: { tip?: string; children: Snippet } = $props();
</script>

<span class="stat" data-tip={tip}>{@render children()}</span>

<style>
  .stat { height: 24px; padding: 0 var(--space-1); display: inline-flex; align-items: center; gap: 6px; white-space: nowrap; flex: none; font-size: 14px; font-weight: 500; color: var(--ink-2); font-variant-numeric: tabular-nums; }
</style>
