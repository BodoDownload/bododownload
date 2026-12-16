<!-- One action in an ActionSheet: an icon disc over a short label. -->
<script lang="ts">
  import type { Component } from 'svelte';
  import IconButton from './IconButton.svelte';

  let { label, icon: Icon, danger = false, onclick }: {
    label: string;
    icon: Component<{ size?: number }>;
    danger?: boolean;
    onclick: () => void;
  } = $props();
</script>

<button type="button" {onclick}><IconButton as="span" variant={danger ? 'danger' : 'soft'} size="lg"><Icon size={20} /></IconButton>{label}</button>

<style>
  button { display: flex; flex-direction: column; align-items: center; gap: 6px; }
  /* Press anywhere on the action, label included, and the disc answers. */
  button:active :global(.ib) { transform: scale(0.95); }
</style>
