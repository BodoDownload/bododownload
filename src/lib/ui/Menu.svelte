<script lang="ts" module>
  import type { Component } from 'svelte';
  export type MenuItem = { label: string; icon: Component<{ size?: number }>; run: () => void; danger?: boolean; kbd?: string } | 'separator';
</script>

<!--
  Context menu at the pointer: flips to stay on screen, arrow keys move, Escape or a click away closes.
  It grows from the click point and fades out; while it fades it is inert and ignores keys.
-->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { pop } from './motion';

  let { title, items, x, y, onClose }: { title: string; items: MenuItem[]; x: number; y: number; onClose: () => void } = $props();
  let menu = $state<HTMLDivElement>();
  let left = $state(0);
  let top = $state(0);
  let origin = $state('top left');

  function choose(item: Exclude<MenuItem, 'separator'>) {
    onClose();
    item.run();
  }

  // Placed again whenever the point changes: a right-click while the menu fades out reopens it there.
  $effect(() => {
    const at = { x, y };
    void tick().then(() => {
      if (!menu) return;
      // Measure the final size, independent of the opening scale animation.
      const gap = 8;
      const { offsetWidth: width, offsetHeight: height } = menu;
      const flipX = at.x + gap + width > innerWidth - gap;
      const flipY = at.y + gap + height > innerHeight - gap;
      left = flipX ? Math.max(gap, at.x - gap - width) : at.x + gap;
      top = flipY ? Math.max(gap, at.y - gap - height) : at.y + gap;
      origin = (flipY ? 'bottom' : 'top') + ' ' + (flipX ? 'right' : 'left');
      menu.querySelector<HTMLButtonElement>('button')?.focus({ preventScroll: true });
    });
  });

  onMount(() => {
    // An outgoing menu is inert: it must not swallow the next Escape or arrow key.
    const live = () => !!menu && !menu.inert;
    const away = (event: PointerEvent) => { if (live() && !menu?.contains(event.target as Node)) onClose(); };
    const key = (event: KeyboardEvent) => {
      if (!live()) return;
      if (event.key === 'Delete' || event.key === 'Backspace') {
        if (event.defaultPrevented || event.isComposing || !menu?.contains(document.activeElement)) return;
        if (event.repeat || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
        const item = items.find(entry => entry !== 'separator' && entry.danger && entry.kbd === 'Del');
        if (item && item !== 'separator') {
          event.preventDefault();
          choose(item);
        }
        return;
      }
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
    const leave = () => { if (live()) onClose(); };
    addEventListener('blur', leave);
    addEventListener('resize', leave);
    return () => {
      removeEventListener('pointerdown', away, true);
      removeEventListener('keydown', key, true);
      removeEventListener('blur', leave);
      removeEventListener('resize', leave);
    };
  });
</script>

<div class="menu" role="menu" aria-label={title} bind:this={menu} style:left={left + 'px'} style:top={top + 'px'} style:--origin={origin} transition:pop|global>
  <div class="title">{title}</div>
  {#each items as item, index (index)}
    {#if item === 'separator'}<hr>{:else}
      <button type="button" role="menuitem" class:danger={item.danger} onclick={() => choose(item)}>
        <item.icon size={17} />{item.label}{#if item.kbd}<kbd>{item.kbd}</kbd>{/if}
      </button>
    {/if}
  {/each}
</div>

<style>
  .menu { position: fixed; z-index: 80; width: 252px; padding: 6px; border-radius: var(--r-lg); background: var(--sheet); box-shadow: var(--e2); transform-origin: var(--origin, top left); }
  .title { font-size: 12px; font-weight: 600; color: var(--mute); height: 28px; padding: 0 10px; display: flex; align-items: center; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .menu button { width: 100%; display: flex; align-items: center; gap: 10px; height: 34px; padding: 0 10px; border-radius: 8px; font-size: 14px; text-align: left; }
  .menu button:hover, .menu button:focus-visible { background: var(--fill); outline: none; }
  .menu button.danger { color: var(--danger-ink); }
  .menu kbd { margin-left: auto; font: 500 12px var(--font); color: var(--mute); }
  .menu hr { border: 0; height: 1px; background: var(--line); margin: 5px 8px; }
</style>
