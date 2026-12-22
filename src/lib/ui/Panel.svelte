<!--
  Side panel for Settings and Details: a drawer from the right on desktop, a full-screen page with
  Back on phones. Escape is handled by the app shell so it can close the top-most layer first.
  It slides out the way it came when the app removes it, and reverses if reopened part-way.
  That reversal keeps this component, so the app calls `focus` each time the panel opens.
-->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import { fade, slideIn } from './motion';
  import IconButton from './IconButton.svelte';
  import { IconBack, IconClose } from '$lib/icons';

  let { title, page = false, onClose, children }: {
    title: string;
    page?: boolean;
    onClose: () => void;
    children: Snippet;
  } = $props();

  let head = $state<HTMLDivElement>();
  /** Moves the focus to Back or Close. */
  export function focus() { head?.querySelector('button')?.focus({ preventScroll: true }); }
</script>

{#if page}
  <div class="page-full" role="dialog" aria-label={title} transition:slideIn|global>
    <div class="head" bind:this={head}><IconButton label="Back" tip={false} variant="soft" size="lg" onclick={onClose}><IconBack size={20} /></IconButton><h2>{title}</h2></div>
    <div class="body">{@render children()}</div>
  </div>
{:else}
  <div class="scrim" role="presentation" transition:fade|global onclick={onClose}></div>
  <aside class="drawer" aria-label={title} transition:slideIn|global>
    <div class="head" bind:this={head}><h2>{title}</h2><IconButton label="Close" tip={false} variant="soft" onclick={onClose}><IconClose size={18} /></IconButton></div>
    <div class="body">{@render children()}</div>
  </aside>
{/if}

<style>
  .scrim { position: fixed; inset: 0; z-index: 70; background: var(--scrim); }
  .drawer { position: fixed; z-index: 71; top: 0; right: 0; bottom: 0; width: min(420px, 100vw); background: var(--sheet); box-shadow: var(--e-drawer); display: flex; flex-direction: column; }
  .drawer .head { display: flex; align-items: center; gap: var(--space-3); padding: 18px 18px 10px var(--space-6); }
  .drawer h2 { font-size: 20px; font-weight: 600; letter-spacing: -.02em; flex: 1; }
  .body { display: flex; flex-direction: column; gap: 26px; }
  .drawer .body { flex: 1; overflow: auto; padding: 6px var(--space-6) var(--space-7); }

  .page-full { position: fixed; inset: 0; z-index: 72; background: var(--bg); overflow: auto; padding: calc(env(safe-area-inset-top) + 12px) calc(var(--space-4) + env(safe-area-inset-right)) 40px calc(var(--space-4) + env(safe-area-inset-left)); }
  .page-full .head { display: flex; align-items: center; gap: 10px; margin-bottom: 18px; }
  .page-full h2 { font-size: 22px; font-weight: 600; letter-spacing: -.02em; }
</style>
