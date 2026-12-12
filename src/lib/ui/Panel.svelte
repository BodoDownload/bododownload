<!--
  Side panel for Settings and Details: a drawer from the right on desktop, a full-screen page with
  Back on phones. Escape is handled by the app shell so it can close the top-most layer first.
-->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import { fade } from 'svelte/transition';
  import IconButton from './IconButton.svelte';
  import { IconBack, IconClose } from '$lib/icons';

  let { title, page = false, onClose, children }: {
    title: string;
    page?: boolean;
    onClose: () => void;
    children: Snippet;
  } = $props();
</script>

{#if page}
  <div class="page-full" role="dialog" aria-label={title}>
    <div class="head"><IconButton label="Back" tip={false} variant="soft" size="lg" onclick={onClose}><IconBack size={20} /></IconButton><h2>{title}</h2></div>
    <div class="body">{@render children()}</div>
  </div>
{:else}
  <div class="scrim" role="presentation" transition:fade={{ duration: 150 }} onclick={onClose}></div>
  <aside class="drawer" aria-label={title}>
    <div class="head"><h2>{title}</h2><IconButton label="Close" tip={false} variant="soft" onclick={onClose}><IconClose size={18} /></IconButton></div>
    <div class="body">{@render children()}</div>
  </aside>
{/if}

<style>
  .scrim { position: fixed; inset: 0; z-index: 70; background: color-mix(in srgb, #000 28%, transparent); animation: fade 200ms ease; }
  .drawer { position: fixed; z-index: 71; top: 0; right: 0; bottom: 0; width: min(420px, 100vw); background: var(--sheet); box-shadow: -1px 0 0 var(--line), -24px 0 48px color-mix(in srgb, #000 14%, transparent); display: flex; flex-direction: column; animation: drawer-in var(--dur-drawer) var(--ease-drawer); }
  .drawer .head { display: flex; align-items: center; gap: var(--space-3); padding: 18px 18px 10px var(--space-6); }
  .drawer h2 { font-size: 20px; font-weight: 600; letter-spacing: -.02em; flex: 1; }
  .body { display: flex; flex-direction: column; gap: 26px; }
  .drawer .body { flex: 1; overflow: auto; padding: 6px var(--space-6) var(--space-7); }

  .page-full { position: fixed; inset: 0; z-index: 72; background: var(--bg); overflow: auto; padding: calc(env(safe-area-inset-top) + 12px) var(--space-4) 40px; animation: page-in var(--dur-drawer) var(--ease-drawer); }
  .page-full .head { display: flex; align-items: center; gap: 10px; margin-bottom: 18px; }
  .page-full h2 { font-size: 22px; font-weight: 600; letter-spacing: -.02em; }

  @keyframes fade { from { opacity: 0; } }
  @keyframes drawer-in { from { transform: translateX(100%); } }
  @keyframes page-in { from { transform: translateX(100%); } }
  @media (prefers-reduced-motion: reduce) { .drawer, .page-full { animation: fade 150ms ease; } }
</style>
