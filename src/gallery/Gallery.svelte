<!--
  Every Flow component, its main states, and the motion tokens, on any theme. This replaces static design boards: it renders
  the real components with the real tokens, so it can't drift from the app.
-->
<script lang="ts">
  import tokens from '../../design/tokens.json';
  import { THEMES, applyTheme, themeById } from '$lib/design/theme';
  import { ActionSheet, Button, Checkbox, Chip, FloatingBar, IconButton, Menu, Modal, ModalFooter, ModalText, Panel, Segmented, SheetAction, Stat, Stepper, Switch, Toast } from '$lib/ui';
  import { DURATION } from '$lib/design/tokens';
  import { IconClock, IconClose, IconCopy, IconDesktop, IconDown, IconFolder, IconGauge, IconInfo, IconMoon, IconPause, IconPlay, IconSettings, IconSun, IconTrash, KIND_ICON } from '$lib/icons';
  import Octopus from '$lib/brand/Octopus.svelte';

  let themeId = $state('lime');
  $effect(() => applyTheme(themeById(themeId)));

  let mode = $state<'auto' | 'light' | 'dark'>('auto');
  let limit = $state<number | undefined>(10);
  let checked = $state<boolean | 'mixed'>('mixed');
  let on = $state(true);
  let count = $state(3);
  let chip = $state('all');
  let modalOpen = $state(false);
  let menuAt = $state<{ x: number; y: number }>();
  let toastShown = $state(false);
  let panelOpen = $state(false);
  let sheetOpen = $state(false);
  let barShown = $state(false);
  let played = $state(0);

  const ROLES = ['bg', 'surface', 'sheet', 'ink', 'ink-2', 'mute', 'line', 'fill', 'fill-2', 'accent', 'on-accent', 'danger', 'danger-ink', 'danger-tint', 'chrome', 'on-chrome'];
  const KINDS = Object.keys(KIND_ICON) as (keyof typeof KIND_ICON)[];
  const VARIANTS = ['plain', 'soft', 'chrome', 'accent', 'danger'] as const;
</script>

<main>
  <header>
    <Octopus size={56} label="BodoDownload" />
    <div>
      <h1>Flow components</h1>
      <p>Live from <code>src/lib/ui</code> and <code>design/tokens.json</code>. Pick a theme to see every part in it.</p>
    </div>
    <label class="pick">Theme
      <select bind:value={themeId}>
        {#each THEMES as theme (theme.id)}<option value={theme.id}>{theme.name} · {theme.mode}</option>{/each}
      </select>
    </label>
  </header>

  <section>
    <h2>Colour roles</h2>
    <div class="swatches">
      {#each ROLES as role (role)}
        <div class="swatch"><i style:background={`var(--${role})`}></i><code>--{role}</code></div>
      {/each}
    </div>
    <h3>File kinds</h3>
    <div class="row">
      {#each KINDS as kind (kind)}
        {@const Icon = KIND_ICON[kind]}
        <div class="kind" style:background={`var(--k-${kind})`} data-tip={kind}><Icon size={20} /></div>
      {/each}
    </div>
  </section>

  <section>
    <h2>Type</h2>
    {#each Object.entries(tokens.type) as [name, spec] (name)}
      {#if name !== 'display'}
        {@const t = spec as { size: number; line: number; weight: number }}
        <p class="type" style:font-size={`var(--type-${name}-size)`} style:line-height={`var(--type-${name}-line)`}
          style:font-weight={`var(--type-${name}-weight)`} style:letter-spacing={`var(--type-${name}-tracking)`}>
          {name} <small>{t.size}/{t.line} · {t.weight}</small>
        </p>
      {/if}
    {/each}
    <p class="display">2<small>min</small></p>
  </section>

  <section>
    <h2>Space, radius, elevation</h2>
    <div class="row">{#each tokens.space as _, index (index)}<div class="space" style:width={`var(--space-${index})`} data-tip={`--space-${index}`}></div>{/each}</div>
    <div class="row">{#each Object.keys(tokens.radius) as r (r)}<div class="radius" style:border-radius={`var(--r-${r})`}>{r}</div>{/each}</div>
    <div class="row">{#each Object.keys(tokens.elevation) as e (e)}<div class="elev" style:box-shadow={`var(--e${/^\d+$/.test(e) ? e : '-' + e})`}>{e}</div>{/each}</div>
  </section>

  <section>
    <h2>Buttons</h2>
    <div class="row">
      <Button>Default</Button><Button variant="primary">Primary</Button><Button variant="accent">Accent</Button>
      <Button variant="danger">Delete</Button><Button disabled>Disabled</Button><Button size="sm">Small</Button>
      <Button size="field"><IconFolder size={16} /> Field</Button>
    </div>
    <div class="row"><Button variant="primary" size="xl" wide>Full width</Button></div>
    <h3>Icon buttons</h3>
    {#each ['md', 'lg'] as const as size (size)}
      <div class="row">
        {#each VARIANTS as variant (variant)}<IconButton label={variant} {variant} {size}><IconPause size={18} /></IconButton>{/each}
        <IconButton label="Disabled" variant="soft" {size} disabled><IconPlay size={18} /></IconButton>
      </div>
    {/each}
    <div class="row chrome on-dark">
      <IconButton label="Close" variant="on-chrome" size="lg"><IconClose size={19} /></IconButton>
      <IconButton label="Delete" variant="on-chrome-danger" size="lg"><IconTrash size={19} /></IconButton>
      <Button variant="on-chrome" size="sm">Undo</Button>
    </div>
  </section>

  <section>
    <h2>Choices</h2>
    <div class="row">
      <Checkbox checked={false} /><Checkbox checked="mixed" /><Checkbox checked={true} />
      <Checkbox {checked} size="md" label="Toggle" onToggle={() => (checked = checked === true ? false : checked === false ? 'mixed' : true)} />
      <Switch checked={on} label="Switch" onchange={(next) => (on = next)} />
    </div>
    <div class="row segs">
      <Segmented label="Appearance" value={mode} onchange={(next) => (mode = next)}
        options={[{ value: 'auto' as const, label: 'Auto', icon: IconDesktop }, { value: 'light' as const, label: 'Light', icon: IconSun }, { value: 'dark' as const, label: 'Dark', icon: IconMoon }]} />
      <Segmented label="Limit" value={limit} onchange={(next) => (limit = next)} options={[{ value: 0, label: 'None' }, { value: 10, label: '10' }, { value: 50, label: '50' }]} />
    </div>
    <div class="row">
      <Stepper value={count} min={1} max={8} onchange={(next) => (count = next)} label="Count" lessLabel="Fewer" moreLabel="More" />
      <Stepper title="At once" value={count} min={1} max={8} onchange={(next) => (count = next)} label="At once" lessLabel="Fewer" moreLabel="More" />
    </div>
    <div class="row">
      <Chip strong pressed={chip === 'all'} onclick={() => (chip = 'all')}>All 12</Chip>
      {#each KINDS.slice(0, 4) as kind (kind)}<Chip pressed={chip === kind} tip={kind} onclick={() => (chip = kind)}>{kind}</Chip>{/each}
      <Stat tip="Speed"><IconGauge size={16} />84 MB/s</Stat><Stat tip="Finishes at"><IconClock size={16} />7:01 AM</Stat><Stat><IconDown size={16} />7.7 GB</Stat>
    </div>
  </section>

  <section>
    <h2>Overlays</h2>
    <div class="row">
      <Button onclick={() => (modalOpen = true)}>Open modal</Button>
      <Button onclick={(event) => (menuAt = { x: event.clientX, y: event.clientY })}>Open menu</Button>
      <Button onclick={() => { toastShown = true; setTimeout(() => (toastShown = false), 4000); }}>Show toast</Button>
      <Button onclick={() => (panelOpen = true)}>Open panel</Button>
      <Button onclick={() => (sheetOpen = true)}>Open action sheet</Button>
      <Button onclick={() => (barShown = !barShown)}>{barShown ? 'Hide' : 'Show'} selection bar</Button>
    </div>
    <div class="sheet-preview">
      <SheetAction label="Pause" icon={IconPause} onclick={() => {}} /><SheetAction label="Link" icon={IconCopy} onclick={() => {}} />
      <SheetAction label="Details" icon={IconInfo} onclick={() => {}} /><SheetAction label="Delete" icon={IconTrash} danger onclick={() => {}} />
    </div>
  </section>

  <section>
    <h2>Motion</h2>
    <p class="note">Press Play to run each curve over its token duration.</p>
    <div class="row"><Button size="sm" onclick={() => played++}>Play</Button></div>
    {#each Object.keys(tokens.ease) as ease (ease)}
      <div class="track"><code>--ease-{ease}</code>
        {#key played}<i style:animation={`gallery-slide var(--dur-drawer) var(--ease-${ease}) both`}></i>{/key}
      </div>
    {/each}
    <div class="durations">
      {#each Object.entries(DURATION) as [name, ms] (name)}<code>{name.replaceAll('_', '-')}</code><span>{ms} ms</span>{/each}
    </div>
  </section>
</main>

<Modal bind:open={modalOpen} title="Delete this download?" closable={false}>
  <ModalText description>It leaves the list. The file goes to the Trash.</ModalText>
  <ModalFooter note="A note on the left">
    <Button onclick={() => (modalOpen = false)}>Keep</Button>
    <Button variant="danger" onclick={() => (modalOpen = false)}>Delete</Button>
  </ModalFooter>
</Modal>
{#if menuAt}
  <Menu title="design-assets.zip" x={menuAt.x} y={menuAt.y} onClose={() => (menuAt = undefined)}
    items={[{ label: 'Pause', icon: IconPause, run: () => {} }, { label: 'Settings', icon: IconSettings, run: () => {}, kbd: '⌘,' }, 'separator', { label: 'Delete…', icon: IconTrash, danger: true, run: () => {} }]} />
{/if}
{#if panelOpen}
  <Panel title="Download details" onClose={() => (panelOpen = false)}><p>Panel content: Details and Settings use this on desktop.</p></Panel>
{/if}
{#if sheetOpen}
  <ActionSheet title="design-assets.zip" onClose={() => (sheetOpen = false)}>
    <SheetAction label="Pause" icon={IconPause} onclick={() => (sheetOpen = false)} />
    <SheetAction label="Link" icon={IconCopy} onclick={() => (sheetOpen = false)} />
    <SheetAction label="Delete" icon={IconTrash} danger onclick={() => (sheetOpen = false)} />
  </ActionSheet>
{/if}
{#if barShown}
  <FloatingBar label="Selection">
    <IconButton label="Clear selection" variant="on-chrome" size="lg" onclick={() => (barShown = false)}><IconClose size={19} /></IconButton>
    <IconButton label="Pause" variant="on-chrome" size="lg"><IconPause size={19} /></IconButton>
    <IconButton label="Delete" variant="on-chrome-danger" size="lg"><IconTrash size={19} /></IconButton>
  </FloatingBar>
{/if}
{#if toastShown}<Toast message="Deleted 2 downloads." action={{ label: 'Undo', run: () => (toastShown = false) }} />{/if}

<style>
  main { max-width: 960px; margin: 0 auto; padding: var(--space-7) var(--space-6) var(--space-9); display: flex; flex-direction: column; gap: var(--space-8); color: var(--ink); font-family: var(--font); }
  header { display: flex; align-items: center; gap: var(--space-4); }
  header div { flex: 1; }
  h1 { font-size: 28px; font-weight: 600; letter-spacing: -.03em; }
  header p { color: var(--ink-2); font-size: 14px; }
  .pick { display: flex; flex-direction: column; gap: var(--space-1); font-size: 12px; font-weight: 600; color: var(--mute); }
  .pick select { height: 36px; border-radius: var(--r-md); border: 0; padding: 0 var(--space-3); background: var(--surface); box-shadow: var(--e1); }
  section { display: flex; flex-direction: column; gap: var(--space-4); padding: var(--space-6); border-radius: var(--r-xl); background: var(--surface); box-shadow: var(--e1); }
  h2 { font-size: 18px; font-weight: 600; letter-spacing: -.01em; }
  h3 { font-size: 12px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--mute); }
  code { font-family: var(--mono); font-size: 12px; }
  .row { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-3); }
  .chrome { padding: var(--space-2); border-radius: 28px; background: var(--chrome); color: var(--on-chrome); align-self: flex-start; }
  .swatches { display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: var(--space-3); }
  .swatch { display: flex; align-items: center; gap: var(--space-2); }
  .swatch i { width: 32px; height: 32px; border-radius: var(--r-sm); box-shadow: inset 0 0 0 1px var(--line); flex: none; }
  .kind { width: 44px; height: 44px; border-radius: var(--r-md); display: flex; align-items: center; justify-content: center; }
  .type small { font-size: 12px; font-weight: 500; color: var(--mute); margin-left: var(--space-2); }
  .display { font-size: 84px; font-weight: 600; letter-spacing: -.05em; line-height: .95; }
  .display small { font-size: .42em; color: var(--ink-2); }
  .space { height: 24px; background: var(--accent); border-radius: 2px; }
  .radius, .elev { width: 72px; height: 56px; display: flex; align-items: center; justify-content: center; font-size: 12px; color: var(--mute); background: var(--sheet); }
  .radius { box-shadow: inset 0 0 0 1px var(--line); }
  .elev { border-radius: var(--r-md); }
  .segs > :global(*) { width: 300px; }
  .note { color: var(--ink-2); font-size: 14px; }
  .track { position: relative; height: 32px; display: flex; align-items: center; border-radius: var(--r-md); background: var(--fill); padding-left: var(--space-3); }
  .track i { position: absolute; left: 4px; top: 4px; width: 24px; height: 24px; border-radius: var(--r-sm); background: var(--accent); }
  .track code { position: relative; z-index: 1; margin-left: 40px; }
  @keyframes -global-gallery-slide { from { transform: translateX(0); } to { transform: translateX(min(600px, 60vw)); } }
  .durations { display: grid; grid-template-columns: auto 1fr; gap: var(--space-1) var(--space-4); font-size: 13px; }
  .durations span { color: var(--ink-2); font-variant-numeric: tabular-nums; }
  .sheet-preview { display: grid; grid-auto-flow: column; grid-auto-columns: minmax(0, 1fr); gap: var(--space-3); max-width: 360px; font-size: 11px; font-weight: 600; text-align: center; }
</style>
