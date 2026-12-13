<script lang="ts">
  import { middleTruncate } from '$lib/format/flow';
  import './downloads.css';

  // A file name cut in the middle, never at the end: the head shrinks with an ellipsis, the tail (with the extension) always shows.
  let { name, max = 60 }: { name: string; max?: number } = $props();
  let shown = $derived(middleTruncate(name, max));
  let tail = $derived(Math.min(shown.length - 1, Math.max(8, shown.length - Math.max(shown.lastIndexOf('.'), 0) + 4)));
</script>

<span class="midname"><span class="nh">{shown.slice(0, shown.length - tail)}</span><span class="nt">{shown.slice(shown.length - tail)}</span></span>
