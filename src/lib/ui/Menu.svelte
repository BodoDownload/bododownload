<script lang="ts" module>
  import type { Component } from 'svelte';
  export type MenuItem = { label: string; icon: Component<any>; run: () => void; danger?: boolean; kbd?: string } | 'separator';
</script>

<!-- Context menu at the pointer: flips to stay on screen, arrow keys move, Escape or a click away closes. -->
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

<style>
  .menu { position: fixed; z-index: 80; width: 252px; padding: 6px; border-radius: var(--r-lg); background: var(--sheet); box-shadow: var(--e2); transform-origin: var(--origin, top left); animation: menu-in var(--dur-menu) var(--ease-out); }
  @keyframes menu-in { from { opacity: 0; transform: scale(.96); } }
  .title { font-size: 12px; font-weight: 600; color: var(--mute); height: 28px; padding: 0 10px; display: flex; align-items: center; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .menu button { width: 100%; display: flex; align-items: center; gap: 10px; height: 34px; padding: 0 10px; border-radius: 8px; font-size: 14px; text-align: left; }
  .menu button:hover, .menu button:focus-visible { background: var(--fill); outline: none; }
  .menu button.danger { color: var(--danger-ink); }
  .menu kbd { margin-left: auto; font: 500 12px var(--font); color: var(--mute); }
  .menu hr { border: 0; height: 1px; background: var(--line); margin: 5px 8px; }
  @media (prefers-reduced-motion: reduce) { .menu { animation: fade 150ms ease; } }
  @keyframes fade { from { opacity: 0; } }
</style>
