<!-- Actions for the selected downloads. The count doubles as select all / none. -->
<script lang="ts">
  import Checkbox from '$lib/ui/Checkbox.svelte';
  import FloatingBar from '$lib/ui/FloatingBar.svelte';
  import IconButton from '$lib/ui/IconButton.svelte';
  import { IconClose, IconPause, IconPlay, IconTrash } from '$lib/icons';

  let { count, allState, onClear, onSelectAll, onPause, onResume, onDelete }: {
    count: number;
    allState: boolean | 'mixed';
    onClear: () => void;
    onSelectAll: () => void;
    /** Omit an action when none of the selection allows it. */
    onPause?: () => void;
    onResume?: () => void;
    onDelete?: () => void;
  } = $props();
</script>

<FloatingBar label="Selected downloads">
  <IconButton label="Clear selection" tip="Clear (Esc)" variant="on-chrome" size="lg" onclick={onClear}><IconClose size={19} /></IconButton>
  <button type="button" class="count" aria-label={allState === true ? 'Select none' : 'Select all'} onclick={onSelectAll}>
    <Checkbox checked={allState} />{count}
  </button>
  {#if onPause}<IconButton label="Pause selected" tip="Pause" variant="on-chrome" size="lg" onclick={onPause}><IconPause size={19} /></IconButton>{/if}
  {#if onResume}<IconButton label="Resume selected" tip="Resume" variant="on-chrome" size="lg" onclick={onResume}><IconPlay size={19} /></IconButton>{/if}
  {#if onDelete}<IconButton label="Delete selected" tip="Delete (⌫)" variant="on-chrome-danger" size="lg" onclick={onDelete}><IconTrash size={19} /></IconButton>{/if}
</FloatingBar>

<style>
  .count { display: flex; align-items: center; gap: var(--space-2); padding: 0 10px; font-weight: 600; font-variant-numeric: tabular-nums; height: 44px; border-radius: var(--r-full); }
  @media (hover: hover) and (pointer: fine) { .count:hover { background: color-mix(in srgb, var(--on-chrome) 12%, transparent); } }
</style>
