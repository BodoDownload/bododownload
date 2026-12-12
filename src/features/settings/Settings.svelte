<script lang="ts">
  import Segmented from '$lib/ui/Segmented.svelte';
  import Switch from '$lib/ui/Switch.svelte';
  import { onDestroy } from 'svelte';
  import { IconCheck, IconDesktop, IconGauge, IconHold, IconInfinity, IconLayers, IconMinus, IconMoon, IconPlus, IconStreams, IconSun } from '$lib/icons';
  import { THEMES, type Appearance } from '$lib/design/theme';
  import { MAX_ACTIVE, type EngineSettings } from '$lib/api/downloads';

  let { themeId = $bindable(), appearance = $bindable(), connections = $bindable(), shownThemeId, native, engine, onMaxActive, onSpeedLimit, onHold }: {
    themeId: string;
    appearance: Appearance;
    connections: number;
    shownThemeId: string;
    native: boolean;
    engine?: EngineSettings;
    onMaxActive: (count: number) => void;
    onSpeedLimit: (bytesPerSecond: number | null) => void;
    onHold: (held: boolean) => void;
  } = $props();

  const MB = 1_000_000;
  const PRESETS = [10, 50];
  let limitMb = $derived(engine?.speedLimitBytesPerSecond ? Math.round(engine.speedLimitBytesPerSecond / MB * 10) / 10 : null);
  let otherOpen = $state(false);
  let otherDraft = $state('');
  let otherInput = $state<HTMLInputElement>();
  let custom = $derived(otherOpen || (limitMb !== null && !PRESETS.includes(limitMb)));
  $effect(() => { if (limitMb !== null && !PRESETS.includes(limitMb)) otherDraft = String(limitMb); });

  function commitOther() {
    const value = Number.parseFloat(otherDraft.replace(',', '.'));
    if (!Number.isFinite(value) || value <= 0) { otherDraft = limitMb && !PRESETS.includes(limitMb) ? String(limitMb) : ''; return; }
    const mb = Math.min(100_000, Math.round(value * 10) / 10);
    otherDraft = String(mb);
    onSpeedLimit(Math.round(mb * MB));
  }

  let activeDraft = $state('');
  let activeFlash = $state(false);
  $effect(() => { activeDraft = String(engine?.maxActive ?? 3); });
  function commitActive() {
    const current = engine?.maxActive ?? 3;
    const value = Number.parseInt(activeDraft, 10);
    const clamped = Number.isFinite(value) ? Math.min(MAX_ACTIVE, Math.max(1, value)) : current;
    if (clamped !== value) { activeFlash = false; requestAnimationFrame(() => (activeFlash = true)); }
    activeDraft = String(clamped);
    if (clamped !== current) onMaxActive(clamped);
  }

  const MIN = 1, MAX = 16;
  let draft = $state('');
  let flash = $state(false);
  $effect(() => { draft = String(connections); });

  function commit() {
    const value = Number.parseInt(draft, 10);
    const clamped = Number.isFinite(value) ? Math.min(MAX, Math.max(MIN, value)) : connections;
    if (clamped !== value) { flash = false; requestAnimationFrame(() => (flash = true)); }
    connections = clamped;
    draft = String(clamped);
  }

  // Numbers save on blur or Enter. Closing Settings with Escape, or a click that doesn't move
  // focus (WebKit doesn't focus clicked buttons), skips blur, so save what was typed on close.
  onDestroy(() => {
    if (activeDraft !== String(engine?.maxActive ?? 3)) commitActive();
    if (draft !== String(connections)) commit();
    const other = Number.parseFloat(otherDraft.replace(',', '.'));
    if (otherOpen && Number.isFinite(other) && other > 0 && other !== limitMb) commitOther();
  });

  const GROUPS: [string, string][] = [['color', 'Colour'], ['grad', 'Gradient'], ['mono', 'Monochrome']];
  const MODES: [Appearance, string, typeof IconSun][] = [['auto', 'Auto', IconDesktop], ['light', 'Light', IconSun], ['dark', 'Dark', IconMoon]];
  let shown = $derived(THEMES.find(theme => theme.id === shownThemeId));
</script>

<section class="set" aria-labelledby="set-appearance">
  <h3 id="set-appearance">Appearance</h3>
  <Segmented label="Light or dark" value={appearance} onchange={(next) => (appearance = next)}
    options={MODES.map(([value, label, icon]) => ({ value, label, icon }))} />
  <div class="srow"><span class="sl">Theme</span><span class="swatch-name">{shown?.name}</span></div>
  {#each GROUPS as [group, label]}
    <span class="swatch-group" aria-hidden="true">{label}</span>
    <div role="radiogroup" aria-label={label + ' themes'} class="swatches">
      {#each THEMES.filter(theme => theme.group === group) as theme (theme.id)}
        <button type="button" class="swatch" role="radio" aria-checked={themeId === theme.id || shownThemeId === theme.id}
          aria-label={theme.name} data-tip={theme.name} style:background={theme.wall}
          onclick={() => { themeId = theme.id; if (appearance !== 'auto') appearance = theme.mode; }}>
          <i style:background={theme.color.accent}></i>
          {#if shownThemeId === theme.id}<span style="position:absolute; inset:0; display:flex; align-items:center; justify-content:center; color:{theme.color.ink}"><IconCheck size={18} stroke={3} /></span>{/if}
        </button>
      {/each}
    </div>
  {/each}
  <p style="font-size: 12.5px; color: var(--mute)">Auto pairs Lime with Lime Night and Mono with Mono Dark to follow your system.</p>
</section>

<section class="set" aria-labelledby="set-transfers">
  <h3 id="set-transfers">Transfers</h3>
  {#if engine}
    {@const active = engine.maxActive}
    <div class="srow">
      <span class="sl"><IconLayers size={18} /><span>Downloads at once<small>The rest wait in Up next.</small></span></span>
      <span class="step" class:flash={activeFlash}>
        <button type="button" aria-label="Fewer downloads at once" disabled={active <= 1} onclick={() => onMaxActive(active - 1)}><IconMinus size={16} /></button>
        <input type="text" inputmode="numeric" aria-label="Downloads at once" bind:value={activeDraft}
          onblur={commitActive} onkeydown={(event) => { if (event.key === 'Enter') { event.preventDefault(); commitActive(); } }}>
        <button type="button" aria-label="More downloads at once" disabled={active >= MAX_ACTIVE} onclick={() => onMaxActive(active + 1)}><IconPlus size={16} /></button>
      </span>
    </div>
    <div class="srow" style="flex-wrap: wrap">
      <span class="sl"><IconGauge size={18} /><span>Speed limit<small>MB/s, shared by all downloads.</small></span></span>
      <Segmented class="limit" label="Speed limit" iconSize={17} value={otherOpen ? undefined : (limitMb ?? 0)}
        onchange={(next) => { otherOpen = false; onSpeedLimit(next ? next * MB : null); }}
        options={[{ value: 0, icon: IconInfinity, ariaLabel: 'No limit' }, ...PRESETS.map(preset => ({ value: preset, label: String(preset) }))]}>
        {#snippet after()}
          {#if custom}
            <label class="segin" data-on="true">
              <input type="text" inputmode="decimal" aria-label="Custom speed limit in MB/s" placeholder="MB/s"
                bind:this={otherInput} bind:value={otherDraft} onblur={commitOther}
                onkeydown={(event) => { if (event.key === 'Enter') { event.preventDefault(); commitOther(); otherInput?.blur(); } }}>
            </label>
          {:else}
            <button type="button" role="radio" aria-checked="false" tabindex="-1"
              onclick={async () => { otherOpen = true; otherDraft = ''; await Promise.resolve(); otherInput?.focus(); }}><span>Other</span></button>
          {/if}
        {/snippet}
      </Segmented>
    </div>
    <div class="srow">
      <span class="sl" id="hold-label"><IconHold size={18} /><span>Hold the queue<small>{engine.queueHeld ? 'Up next waits until you release it.' : 'Up next starts as soon as there is room.'}</small></span></span>
      <Switch checked={engine.queueHeld} labelledby="hold-label" onchange={(next) => onHold(next)} />
    </div>
  {/if}
  <div class="srow">
    <span class="sl"><IconStreams size={18} /><span>Connections per download<small>Applies to new downloads. Servers may allow fewer.</small></span></span>
    <span class="step" class:flash>
      <button type="button" aria-label="Fewer connections" disabled={connections <= MIN} onclick={() => (connections = Math.max(MIN, connections - 1))}><IconMinus size={16} /></button>
      <input type="text" inputmode="numeric" aria-label="Connections per download" bind:value={draft}
        onblur={commit} onkeydown={(event) => { if (event.key === 'Enter') { event.preventDefault(); commit(); } }}>
      <button type="button" aria-label="More connections" disabled={connections >= MAX} onclick={() => (connections = Math.min(MAX, connections + 1))}><IconPlus size={16} /></button>
    </span>
  </div>
</section>

<style>
  :global(.seg.limit) { width: 100%; }
  .segin input { width: 100%; height: 100%; border: 0; background: transparent; text-align: center; font: inherit; font-variant-numeric: tabular-nums; color: var(--ink); padding: 0 6px; }
  .segin input:focus { outline: none; }
  .segin:focus-within { box-shadow: inset 0 0 0 2px var(--ink); }
</style>
