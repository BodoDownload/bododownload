<!-- Actions for the selected downloads. -->
<script lang="ts">
  import { FloatingBar, IconButton } from '$lib/ui';
  import SelectAllButton from './SelectAllButton.svelte';
  import { IconClose, IconPause, IconPlay, IconTrash } from '$lib/icons';

  let { count, allSelected, onClear, onSelectAll, onPause, onResume, onDelete }: {
    count: number;
    allSelected: boolean;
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
  <SelectAllButton {allSelected} {count} onclick={onSelectAll} />
  {#if onPause}<IconButton label="Pause selected" tip="Pause" variant="on-chrome" size="lg" onclick={onPause}><IconPause size={19} /></IconButton>{/if}
  {#if onResume}<IconButton label="Resume selected" tip="Resume" variant="on-chrome" size="lg" onclick={onResume}><IconPlay size={19} /></IconButton>{/if}
  {#if onDelete}<IconButton label="Delete selected" tip="Delete (Del)" variant="on-chrome-danger" size="lg" onclick={onDelete}><IconTrash size={19} /></IconButton>{/if}
</FloatingBar>
