<script lang="ts">
  import { tick, type Snippet } from 'svelte';
  import { Search, X } from '@lucide/svelte';

  let { brandMark, query = $bindable(), searchOpen = $bindable(false), children }: {
    brandMark: string;
    query: string;
    searchOpen: boolean;
    children: Snippet;
  } = $props();

  let searchInput = $state<HTMLInputElement>();
  let searchButton = $state<HTMLButtonElement>();

  async function openSearch() {
    searchOpen = true;
    await tick();
    searchInput?.focus();
  }

  export async function closeSearch() {
    query = '';
    searchOpen = false;
    await tick();
    searchButton?.focus();
  }

  export function focusSearch() {
    return openSearch();
  }
</script>

<div class="phone-app-brand"><img src={brandMark} width="32" height="32" alt=""><span>BodoDownload</span></div>

<header class="phone-header" class:searching={searchOpen}>
  <h1>Downloads</h1>
  {#if searchOpen}
    <div class="phone-search">
      <Search size={19} aria-hidden="true" />
      <input type="search" bind:this={searchInput} bind:value={query} aria-label="Search downloads"
        placeholder="Search downloads" enterkeyhint="search" autocomplete="off"
        onkeydown={(event) => { if (event.key === 'Escape') void closeSearch(); }}>
    </div>
    <button class="phone-icon-button" type="button" aria-label="Close search" onclick={closeSearch}><X size={21} aria-hidden="true" /></button>
  {:else}
    <button class="phone-icon-button" type="button" bind:this={searchButton} aria-label="Search downloads" onclick={openSearch}><Search size={19} aria-hidden="true" /></button>
  {/if}
</header>

{@render children()}
