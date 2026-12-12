<script lang="ts" module>
  import type { Component } from 'svelte';
  export type MenuItem = { label: string; icon: Component<any>; run: () => void; danger?: boolean; kbd?: string } | 'separator';
</script>

<script lang="ts">
  import { onMount, tick } from 'svelte';

  let { title, items, x, y, onClose }: { title: string; items: MenuItem[]; x: number; y: number; onClose: () => void } = $props();
  let menu = $state<HTMLDivElement>();
  let left = $state(0);
  let top = $state(0);
  let origin = $state('top left');

  onMount(() => {
    void tick().then(() => {
      if (!menu) return;
      const rect = menu.getBoundingClientRect();
      const flipX = x + rect.width > innerWidth - 8;
      const flipY = y + rect.height > innerHeight - 8;
      left = flipX ? Math.max(8, x - rect.width) : x;
      top = flipY ? Math.max(8, y - rect.height) : y;
      origin = (flipY ? 'bottom' : 'top') + ' ' + (flipX ? 'right' : 'left');
      menu.querySelector<HTMLButtonElement>('button')?.focus({ preventScroll: true });
    });
    const away = (event: PointerEvent) => { if (!menu?.contains(event.target as Node)) onClose(); };
    const key = (event: KeyboardEvent) => {
      if (event.key === 'Escape') { event.preventDefault(); onClose(); }
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        const buttons = [...(menu?.querySelectorAll<HTMLButtonElement>('button') ?? [])];
        const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
        buttons[(index + (event.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length]?.focus();
      }
    };
    addEventListener('pointerdown', away, true);
    addEventListener('keydown', key, true);
    addEventListener('blur', onClose);
    addEventListener('resize', onClose);
    return () => {
      removeEventListener('pointerdown', away, true);
      removeEventListener('keydown', key, true);
      removeEventListener('blur', onClose);
      removeEventListener('resize', onClose);
    };
  });
</script>

<div class="menu" role="menu" aria-label={title} bind:this={menu} style:left={left + 'px'} style:top={top + 'px'} style:--origin={origin}>
  <div class="title">{title}</div>
  {#each items as item}
    {#if item === 'separator'}<hr>{:else}
      <button type="button" role="menuitem" class:danger={item.danger} onclick={() => { onClose(); item.run(); }}>
        <item.icon size={17} />{item.label}{#if item.kbd}<kbd>{item.kbd}</kbd>{/if}
      </button>
    {/if}
  {/each}
</div>
