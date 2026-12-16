<script lang="ts">
  import { Button, Segmented, Stepper, Switch } from '$lib/ui';
  import { onDestroy, tick } from 'svelte';
  import { fromKeyboard } from '$lib/ui/motion';
  import { IconBrowser, IconCheck, IconDesktop, IconExternal, IconFolder, IconGauge, IconInfinity, IconLayers, IconMinus, IconMoon, IconStreams, IconSun } from '$lib/icons';
  import { THEMES, type Appearance } from '$lib/design/theme';
  import { MAX_ACTIVE, type EngineSettings } from '$lib/api/downloads';
  import { browserConnector, openExtensionPage, type BrowserConnector } from '$lib/api/browser';

  let { nativeQueue = $bindable(), themeId = $bindable(), appearance = $bindable(), connections = $bindable(), shownThemeId, native, desktop, engine, onMaxActive, onSpeedLimit, onError }: {
    nativeQueue?: boolean;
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
    onError: (message: string) => void;
  } = $props();

  // Asking also registers again, so a browser installed since the app started shows up.
  let connector = $state<BrowserConnector | null>();
  $effect(() => {
    if (!desktop) return;
    browserConnector().then(value => { connector = value; }, error => {
      connector = null;
      onError(error instanceof Error ? error.message : String(error));
    });
  });
  const listFormat = new Intl.ListFormat(undefined, { type: 'conjunction' });

  function getExtension(folder = false) {
    openExtensionPage(folder).catch(error => onError(error instanceof Error ? error.message : String(error)));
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

  const MIN = 1, MAX = 64;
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
  // Opening or closing the full grid grows or shrinks the picker instead of jumping, and the
  // tiles that appear settle in a short cascade. A second tap mid-way starts from where it is.
  const ORDER = GROUPS.flatMap(([group]) => THEMES.filter(theme => theme.group === group)).map(theme => theme.id);
  let picker = $state<HTMLDivElement>();
  let toggled = $state(false);
  let resize: Animation | undefined;
  let resizing = $state(false);
  async function showAll(next: boolean) {
    const from = picker?.offsetHeight;
    resize?.cancel();
    allThemes = next;
    // Enter or Space on the toggle: the grid just changes, like every keyboard action.
    const keyed = fromKeyboard();
    toggled = !keyed;
    await tick();
    if (keyed || !picker || from === undefined || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const css = getComputedStyle(picker);
    resizing = true;
    resize = picker.animate([{ height: `${from}px` }, { height: `${picker.offsetHeight}px` }], {
      duration: parseFloat(css.getPropertyValue('--dur-row-move')),
      easing: css.getPropertyValue('--ease-out'),
    });
    resize.onfinish = resize.oncancel = () => (resizing = false);
  }
  function pick(theme: (typeof THEMES)[number]) {
    themeId = theme.id;
    if (appearance !== 'auto') appearance = theme.mode;
  }
</script>

<section class="set" aria-labelledby="set-appearance">
  <h3 id="set-appearance">Appearance</h3>
  {#if nativeQueue !== undefined}
    <div class="srow">
      <span class="sl" id="native-queue-label"><IconDesktop size={18} /><span>Use the native Windows queue<small>Opens on your next launch. Settings and details open in the full app.</small></span></span>
      <Switch checked={nativeQueue} labelledby="native-queue-label" onchange={(value) => (nativeQueue = value)} />
    </div>
  {/if}
  <Segmented label="Light or dark" value={appearance} onchange={(next) => (appearance = next)}
    options={MODES.map(([value, label, icon]) => ({ value, label, icon }))} />
  <div class="srow"><span class="sl">Theme</span><span class="swatch-name">{shown?.name}</span></div>
  {#snippet swatch(theme: (typeof THEMES)[number], order: number)}
    <button type="button" class="swatch" style:--i={order} role="radio" aria-checked={themeId === theme.id || shownThemeId === theme.id}
      aria-label={theme.name} data-tip={theme.name} style:background={theme.wall} onclick={() => pick(theme)}>
      <i style:background={theme.color.accent}></i>
      {#if shownThemeId === theme.id}<span class="on" style:color={theme.color.ink}><IconCheck size={18} stroke={3} /></span>{/if}
    </button>
  {/snippet}
  <div class="picker" class:animated={toggled} class:resizing bind:this={picker}>
  {#if allThemes}
    {#each GROUPS as [group, label], index}
      <span class="swatch-group" style:--i={ORDER.findIndex(id => THEMES.find(theme => theme.id === id)?.group === group)} aria-hidden="true">{label}</span>
      <div role="radiogroup" aria-label={label + ' themes'} class="swatches">
        {#each THEMES.filter(theme => theme.group === group) as theme (theme.id)}{@render swatch(theme, ORDER.indexOf(theme.id))}{/each}
        {#if index === GROUPS.length - 1}
          <button type="button" class="swatch more" style:--i={ORDER.length} aria-expanded="true" aria-label="Show fewer themes" data-tip="Fewer" onclick={() => showAll(false)}><IconMinus size={18} /></button>
        {/if}
      </div>
    {/each}
    <p class="swatch-note" style:--i={ORDER.length}>Auto pairs Lime with Lime Night and Mono with Mono Dark to follow your system.</p>
  {:else}
    <div role="radiogroup" aria-label="Themes" class="swatches">
      {#each featured as theme, index (theme.id)}{@render swatch(theme, index)}{/each}
      <button type="button" class="swatch more" style:--i={featured.length} aria-expanded="false" aria-label={'Show all ' + THEMES.length + ' themes'} data-tip="All themes"
        onclick={() => showAll(true)}>+{THEMES.length - featured.length}</button>
    </div>
  {/if}
  </div>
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
  {/if}
  <div class="srow">
    <span class="sl"><IconStreams size={18} /><span>Connections per download<small>Applies to new downloads. Servers may allow fewer.</small></span></span>
    <Stepper value={connections} min={MIN} max={MAX} onchange={(next) => (connections = next)}
      label="Connections per download" lessLabel="Fewer connections" moreLabel="More connections" />
  </div>
</section>

{#if desktop && connector}
<section class="set" aria-labelledby="set-browser">
  <h3 id="set-browser">Browser</h3>
  <div class="srow">
    <span class="sl"><IconBrowser size={18} /><span>Browser extension<small>
      {#if connector.browsers.length}Works with {listFormat.format(connector.browsers)}
      {:else}Open your browser once, then reopen Settings.{/if}
    </small></span></span>
    {#if connector.store}
      <Button size="sm" onclick={() => getExtension()}>Chrome Web Store<IconExternal size={16} /></Button>
    {:else if connector.folder}
      <Button size="sm" onclick={() => getExtension(true)}><IconFolder size={16} />Show folder</Button>
    {:else}
      <Button size="sm" onclick={() => getExtension()}>Get extension<IconExternal size={16} /></Button>
    {/if}
  </div>
  {#if connector.folder}
    <details class="extension-setup" open={!connector.store}>
      <summary>Install from the included folder</summary>
      {#if connector.store}
        <Button size="sm" onclick={() => getExtension(true)}><IconFolder size={16} />Show folder</Button>
      {/if}
      <ol>
        <li>Open your browser’s Extensions page and enable <strong>Developer mode</strong>.</li>
        <li>Choose <strong>Load unpacked</strong> and select the <strong>BodoDownload Extension</strong> folder. You can copy its location below.</li>
      </ol>
      <input class="input" aria-label="Extension folder path" readonly value={connector.folder.replace(/^\\\\\?\\(?=[a-z]:\\)/i, '')} onfocus={event => event.currentTarget.select()} />
    </details>
  {/if}
</section>
{/if}

<style>
  .extension-setup { border-radius: var(--r-md); padding: 12px 14px; background: var(--fill); color: var(--ink-2); font-size: 13px; line-height: 1.5; }
  .extension-setup summary { color: var(--ink); font-weight: 600; cursor: pointer; }
  .extension-setup[open] summary { margin-bottom: 8px; }
  .extension-setup ol { padding-left: 18px; margin: 8px 0; }
  .extension-setup li + li { margin-top: 5px; }
  .extension-setup input { height: 36px; font-size: 13px; user-select: text; }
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
  .swatch.more { transition: transform var(--dur-press) var(--ease-out); }
  .swatch.more:active { transform: scale(0.95); }
  /* Rings on the chosen theme sit outside the tiles, so clip only while the height moves. */
  .picker.resizing { overflow: clip; }
  /* Only after the person opens or closes the grid: opening Settings already has its own motion.
     Tiles cascade with gaps that shrink (18, 13, 9, 6 ms…) and stop growing after the sixth, so
     the wave settles within 300 ms. Group labels and the note are decoration: they only fade. */
  .picker.animated :is(.swatch, .swatch-group, .swatch-note) {
    animation: swatch-in var(--dur-row-enter) var(--ease-out) backwards;
    animation-delay: calc(60ms * (1 - pow(0.7, min(var(--i, 0), 6))));
  }
  .picker.animated :is(.swatch-group, .swatch-note) { animation-name: swatch-fade; }
  @keyframes swatch-in { from { opacity: 0; transform: scale(0.92); } }
  @media (prefers-reduced-motion: reduce) {
    .picker.animated :is(.swatch, .swatch-group, .swatch-note) { animation-name: swatch-fade; animation-delay: 0ms; }
  }
  @keyframes swatch-fade { from { opacity: 0; } }

  :global(.speed-limit) { width: 100%; }
  .segin input { width: 100%; height: 100%; border: 0; background: transparent; text-align: center; font: inherit; font-variant-numeric: tabular-nums; color: var(--ink); padding: 0 6px; }
  .segin input:focus { outline: none; }
  .segin:focus-within { box-shadow: inset 0 0 0 2px var(--ink); }
</style>
