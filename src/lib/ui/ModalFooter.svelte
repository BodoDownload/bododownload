<!-- Action row at the bottom of a Modal: actions sit right, an optional note sits left. -->
<script lang="ts">
  import type { Snippet } from 'svelte';

  let { note, children }: { note?: string; children: Snippet } = $props();
</script>

<div class="foot">
  {#if note}<span class="note">{note}</span>{/if}
  {@render children()}
</div>

<style>
  .foot { display: flex; justify-content: flex-end; align-items: center; gap: var(--space-2); margin-top: var(--space-5); }
  .note { margin-right: auto; font-size: 12.5px; color: var(--mute); }
</style>
