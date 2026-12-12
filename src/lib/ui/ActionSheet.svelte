<!-- Bottom sheet of actions for one item on phones. Fill it with SheetAction buttons. -->
<script lang="ts">
  import type { Snippet } from 'svelte';

  let { title, onClose, children }: { title: string; onClose: () => void; children: Snippet } = $props();
</script>

<div class="scrim" role="presentation" onclick={onClose}></div>
<div class="sheet" role="dialog" aria-label={title}>
  <span class="grab"></span>
  <p class="title">{title}</p>
  <div class="actions">{@render children()}</div>
</div>

<style>
  .scrim { position: fixed; inset: 0; z-index: 70; background: color-mix(in srgb, #000 28%, transparent); animation: fade 200ms ease; }
  .sheet { position: fixed; z-index: 71; left: 0; right: 0; bottom: 0; max-height: 92vh; overflow: auto; border-radius: var(--r-2xl) var(--r-2xl) 0 0; background: var(--sheet); box-shadow: 0 -12px 40px color-mix(in srgb, #000 16%, transparent); padding: var(--space-2) var(--space-5) calc(24px + env(safe-area-inset-bottom)); animation: sheet-in var(--dur-sheet) var(--ease-drawer); touch-action: none; }
  .grab { display: block; width: 36px; height: 5px; border-radius: 3px; background: var(--fill-2); margin: 2px auto 14px; }
  .title { font-size: 13px; font-weight: 600; color: var(--mute); text-align: center; margin-bottom: var(--space-4); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .actions { display: grid; grid-auto-flow: column; grid-auto-columns: minmax(0, 1fr); gap: var(--space-3); text-align: center; font-size: 11px; font-weight: 600; }
  @keyframes fade { from { opacity: 0; } }
  @keyframes sheet-in { from { transform: translateY(100%); } }
</style>
