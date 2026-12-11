<script lang="ts">
  import { ArrowDownToLine, Plus, Settings2 } from '@lucide/svelte';

  let { screen, onDownloads, onAdd, onSettings }: {
    screen: 'downloads' | 'settings';
    onDownloads: () => void;
    onAdd: () => void;
    onSettings: () => void;
  } = $props();
</script>

<nav class="phone-dock" aria-label="Main navigation">
  <button class="phone-tab" type="button" aria-current={screen === 'downloads' ? 'page' : undefined} onclick={onDownloads}>
    <ArrowDownToLine size={23} strokeWidth={1.8} aria-hidden="true" />
    <span>Downloads</span>
  </button>

  <button class="phone-tab phone-add" type="button" aria-haspopup="dialog" onclick={onAdd}>
    <span class="phone-add-icon"><Plus size={21} strokeWidth={2.2} aria-hidden="true" /></span>
    <span>Add link</span>
  </button>

  <button class="phone-tab" type="button" aria-current={screen === 'settings' ? 'page' : undefined} onclick={onSettings}>
    <Settings2 size={23} strokeWidth={1.8} aria-hidden="true" />
    <span>Settings</span>
  </button>
</nav>
