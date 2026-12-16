// One tooltip for every `data-tip` element. It is drawn in the browser's top layer (or, where
// popovers are missing, fixed to the window), so no row, card, panel or dialog that clips its
// contents can cut it off, and it moves above or inside the window when there is no room below.
import { DURATION } from '$lib/design/tokens';

const GAP = 6;
const EDGE = 8;
// Moving straight from one tip to the next shows the next one at once, like native tooltips.
const WARM_MS = 300;

export function installTooltips(doc: Document = document): () => void {
  const view = doc.defaultView;
  if (!view || !view.matchMedia('(hover: hover) and (pointer: fine)').matches) return () => {};

  const tip = doc.createElement('div');
  tip.className = 'tip';
  tip.setAttribute('aria-hidden', 'true');
  const topLayer = typeof tip.showPopover === 'function';
  if (topLayer) tip.popover = 'manual';
  doc.body.append(tip);

  let target: HTMLElement | null = null;
  let timer = 0;
  let cooled = 0;
  let warmUntil = 0;

  const place = (anchor: HTMLElement) => {
    const a = anchor.getBoundingClientRect();
    const t = tip.getBoundingClientRect();
    const width = doc.documentElement.clientWidth;
    const height = doc.documentElement.clientHeight;
    const left = Math.min(Math.max(a.left + a.width / 2 - t.width / 2, EDGE), Math.max(EDGE, width - EDGE - t.width));
    const below = a.bottom + GAP;
    const top = below + t.height <= height - EDGE ? below : Math.max(EDGE, a.top - GAP - t.height);
    tip.style.left = `${Math.round(left)}px`;
    tip.style.top = `${Math.round(top)}px`;
    tip.dataset.side = top === below ? 'below' : 'above';
  };

  const show = () => {
    if (!target?.isConnected) return hide();
    const text = target.dataset.tip;
    if (!text) return hide();
    tip.textContent = text;
    if (topLayer && !tip.matches(':popover-open')) tip.showPopover();
    tip.dataset.open = '';
    place(target);
    view.clearTimeout(cooled);
    tip.classList.add('on');
  };

  function hide() {
    view!.clearTimeout(timer);
    if (target && tip.classList.contains('on')) warmUntil = performance.now() + WARM_MS;
    target = null;
    tip.classList.remove('on');
    view!.clearTimeout(cooled);
    cooled = view!.setTimeout(() => {
      delete tip.dataset.open;
      if (topLayer && tip.matches(':popover-open')) tip.hidePopover();
    }, DURATION.tooltip);
  }

  const over = (event: PointerEvent) => {
    if (event.pointerType !== 'mouse') return;
    const next = (event.target as Element | null)?.closest?.<HTMLElement>('[data-tip]') ?? null;
    if (next === target) return;
    if (target) hide();
    if (!next) return;
    target = next;
    view.clearTimeout(timer);
    const delay = performance.now() < warmUntil ? 0 : DURATION.tooltip_delay;
    timer = view.setTimeout(show, delay);
  };
  const out = (event: PointerEvent) => {
    if (!target) return;
    const to = event.relatedTarget as Node | null;
    if (to && target.contains(to)) return;
    hide();
  };
  const away = () => { if (target) { warmUntil = 0; hide(); } };

  doc.addEventListener('pointerover', over);
  doc.addEventListener('pointerout', out);
  doc.addEventListener('pointerdown', away, true);
  doc.addEventListener('keydown', away, true);
  doc.addEventListener('scroll', away, true);
  view.addEventListener('blur', away);
  view.addEventListener('resize', away);

  return () => {
    away();
    doc.removeEventListener('pointerover', over);
    doc.removeEventListener('pointerout', out);
    doc.removeEventListener('pointerdown', away, true);
    doc.removeEventListener('keydown', away, true);
    doc.removeEventListener('scroll', away, true);
    view.removeEventListener('blur', away);
    view.removeEventListener('resize', away);
    tip.remove();
  };
}
