<script lang="ts">
  import { Button, Segmented, Stepper, Switch } from '$lib/ui';
  import { onDestroy } from 'svelte';
  import { IconBrowser, IconCheck, IconDesktop, IconExternal, IconGauge, IconHold, IconInfinity, IconLayers, IconMinus, IconMoon, IconStreams, IconSun } from '$lib/icons';
  import { THEMES, type Appearance } from '$lib/design/theme';
  import { MAX_ACTIVE, type EngineSettings } from '$lib/api/downloads';
  import { browserConnector, openExtensionPage } from '$lib/api/browser';

  let { themeId = $bindable(), appearance = $bindable(), connections = $bindable(), shownThemeId, native, desktop, engine, onMaxActive, onSpeedLimit, onHold, onError }: {
    themeId: string;
    appearance: Appearance;
    connections: number;
    shownThemeId: string;
    native: boolean;
    /** Show what only the desktop app has, such as the browser extension. */
    desktop: boolean;
    engine?: EngineSettings;
    onMaxActive: (count: number) => void;
    onSpeedLimit: (bytesPerSecond: number | null) => void;
    onHold: (held: boolean) => void;
    onError: (message: string) => void;
  } = $props();

  // Asking also registers again, so a browser installed since the app started shows up.
  let browsers = $state<string[]>();
  $effect(() => {
    if (!desktop) return;
    browserConnector().then(value => { browsers = value.browsers; }, () => { browsers = []; });
  });
  const listFormat = new Intl.ListFormat(undefined, { type: 'conjunction' });

  function getExtension() {
    openExtensionPage().catch(error => onError(error instanceof Error ? error.message : String(error)));
  }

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

  const MIN = 1, MAX = 16;
  // Closing Settings with Escape, or a click that doesn't move focus (WebKit doesn't focus clicked
  // buttons), skips blur, so save what was typed on close. Steppers do the same for themselves.
  onDestroy(() => {
    const other = Number.parseFloat(otherDraft.replace(',', '.'));
    if (otherOpen && Number.isFinite(other) && other > 0 && other !== limitMb) commitOther();
  });

  const GROUPS: [string, string][] = [['color', 'Colour'], ['grad', 'Gradient'], ['mono', 'Monochrome']];
  const MODES: [Appearance, string, typeof IconSun][] = [['auto', 'Auto', IconDesktop], ['light', 'Light', IconSun], ['dark', 'Dark', IconMoon]];
  let shown = $derived(THEMES.find(theme => theme.id === shownThemeId));

  // Collapsed, the picker is one row: a few themes that show the range, with the one in use always
  // among them, then a tile that opens the rest.
  const FEATURED = ['lime', 'lime-night', 'aurora', 'sakura', 'mono'];
  let allThemes = $state(false);
  let featured = $derived.by(() => {
    const ids = FEATURED.includes(shownThemeId) || !THEMES.some(theme => theme.id === shownThemeId) ? FEATURED : [...FEATURED.slice(0, -1), shownThemeId];
    return ids.map(id => THEMES.find(theme => theme.id === id)!).filter(Boolean);
  });
  function pick(theme: (typeof THEMES)[number]) {
    themeId = theme.id;
    if (appearance !== 'auto') appearance = theme.mode;
  }
</script>

<section class="set" aria-labelledby="set-appearance">
  <h3 id="set-appearance">Appearance</h3>
  <Segmented label="Light or dark" value={appearance} onchange={(next) => (appearance = next)}
    options={MODES.map(([value, label, icon]) => ({ value, label, icon }))} />
  <div class="srow"><span class="sl">Theme</span><span class="swatch-name">{shown?.name}</span></div>
  {#snippet swatch(theme: (typeof THEMES)[number])}
    <button type="button" class="swatch" role="radio" aria-checked={themeId === theme.id || shownThemeId === theme.id}
      aria-label={theme.name} data-tip={theme.name} style:background={theme.wall} onclick={() => pick(theme)}>
      <i style:background={theme.color.accent}></i>
      {#if shownThemeId === theme.id}<span class="on" style:color={theme.color.ink}><IconCheck size={18} stroke={3} /></span>{/if}
    </button>
  {/snippet}
  {#if allThemes}
    {#each GROUPS as [group, label], index}
      <span class="swatch-group" aria-hidden="true">{label}</span>
      <div role="radiogroup" aria-label={label + ' themes'} class="swatches">
        {#each THEMES.filter(theme => theme.group === group) as theme (theme.id)}{@render swatch(theme)}{/each}
        {#if index === GROUPS.length - 1}
          <button type="button" class="swatch more" aria-expanded="true" aria-label="Show fewer themes" data-tip="Fewer" onclick={() => (allThemes = false)}><IconMinus size={18} /></button>
        {/if}
      </div>
    {/each}
    <p class="swatch-note">Auto pairs Lime with Lime Night and Mono with Mono Dark to follow your system.</p>
  {:else}
    <div role="radiogroup" aria-label="Themes" class="swatches">
      {#each featured as theme (theme.id)}{@render swatch(theme)}{/each}
      <button type="button" class="swatch more" aria-expanded="false" aria-label={'Show all ' + THEMES.length + ' themes'} data-tip="All themes"
        onclick={() => (allThemes = true)}>+{THEMES.length - featured.length}</button>
    </div>
  {/if}
</section>

<section class="set" aria-labelledby="set-transfers">
  <h3 id="set-transfers">Transfers</h3>
  {#if engine}
    {@const active = engine.maxActive}
    <div class="srow">
      <span class="sl"><IconLayers size={18} /><span>Downloads at once<small>The rest wait in Up next.</small></span></span>
      <Stepper value={active} min={1} max={MAX_ACTIVE} onchange={onMaxActive}
        label="Downloads at once" lessLabel="Fewer downloads at once" moreLabel="More downloads at once" />
    </div>
    <div class="srow" style="flex-wrap: wrap">
      <span class="sl"><IconGauge size={18} /><span>Speed limit<small>MB/s, shared by all downloads.</small></span></span>
      <Segmented class="speed-limit" label="Speed limit" iconSize={17} value={otherOpen ? undefined : (limitMb ?? 0)}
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
    <Stepper value={connections} min={MIN} max={MAX} onchange={(next) => (connections = next)}
      label="Connections per download" lessLabel="Fewer connections" moreLabel="More connections" />
  </div>
</section>

{#if desktop}
<section class="set" aria-labelledby="set-browser">
  <h3 id="set-browser">Browser</h3>
  <div class="srow">
    <span class="sl"><IconBrowser size={18} /><span>Browser extension<small>
      {#if browsers === undefined}Looking for browsers…
      {:else if browsers.length}Works with {listFormat.format(browsers)}
      {:else}Open Chrome, Edge, Opera or Brave once, then come back{/if}
    </small></span></span>
    <Button size="sm" onclick={getExtension}>Get it<IconExternal size={16} /></Button>
  </div>
</section>
{/if}

<style>
  .swatches { display: grid; grid-template-columns: repeat(auto-fill, minmax(44px, 1fr)); gap: 10px; }
  .swatch { position: relative; aspect-ratio: 1; border-radius: 14px; box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--ink) 16%, transparent); overflow: hidden; }
  .swatch-group { display: block; margin: 12px 0 8px; font-size: 12px; font-weight: 600; color: var(--mute); }
  .swatch i { position: absolute; right: 6px; bottom: 6px; width: 12px; height: 12px; border-radius: 6px; box-shadow: 0 0 0 1.5px color-mix(in srgb, #fff 90%, transparent); } /* design-lint: allow ring over theme previews */
  .swatch[aria-checked='true'] { box-shadow: 0 0 0 2px var(--bg), 0 0 0 4px var(--ink); }
  .swatch-name { font-size: 13px; color: var(--ink-2); }
  .swatch .on { position: absolute; inset: 0; display: flex; align-items: center; justify-content: center; }
  .swatch.more { display: flex; align-items: center; justify-content: center; background: var(--fill); color: var(--ink-2); font-size: 14px; font-weight: 600; font-variant-numeric: tabular-nums; box-shadow: none; }
  @media (hover: hover) and (pointer: fine) { .swatch.more:hover { background: var(--fill-2); color: var(--ink); } }
  .swatch-note { font-size: 12.5px; color: var(--mute); }

  :global(.speed-limit) { width: 100%; }
  .segin input { width: 100%; height: 100%; border: 0; background: transparent; text-align: center; font: inherit; font-variant-numeric: tabular-nums; color: var(--ink); padding: 0 6px; }
  .segin input:focus { outline: none; }
  .segin:focus-within { box-shadow: inset 0 0 0 2px var(--ink); }
</style>
