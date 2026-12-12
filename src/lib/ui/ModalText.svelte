<!-- Body copy in a Modal. `description` marks it as the dialog's accessible description. -->
<script lang="ts">
  import { Dialog } from 'bits-ui';
  import type { Snippet } from 'svelte';

  let { description = false, children }: { description?: boolean; children: Snippet } = $props();
</script>

{#if description}
  <Dialog.Description>{#snippet child({ props })}<div {...props} class="copy">{@render children()}</div>{/snippet}</Dialog.Description>
{:else}
  <p class="copy">{@render children()}</p>
{/if}

<style>
  .copy { color: var(--ink-2); font-size: 14px; line-height: 1.5; margin: 6px 0 var(--space-4); }
</style>
