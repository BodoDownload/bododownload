// Landing page behaviour. Scroll-scrubbed motion runs through GSAP ScrollTrigger; every control
// works without it, and with reduced motion the page shows each element in its final state.
import { gsap } from 'gsap';
import { ScrollTrigger } from 'gsap/ScrollTrigger';

gsap.registerPlugin(ScrollTrigger);

const $ = <T extends Element = HTMLElement>(sel: string, root: ParentNode = document) => root.querySelector<T>(sel);
const $$ = <T extends Element = HTMLElement>(sel: string, root: ParentNode = document) => [...root.querySelectorAll<T>(sel)];
const reduceQuery = matchMedia('(prefers-reduced-motion: reduce)');
const reduced = () => reduceQuery.matches;

/* ---------- Point "Download" at the visitor's own system ---------- */
(() => {
  const ua = navigator.userAgent;
  const os = /Android/i.test(ua) ? 'android' : /Win/i.test(ua) ? 'windows' : /Mac/i.test(ua) && !/iPhone|iPad/i.test(ua) ? 'mac' : /Linux/i.test(ua) ? 'linux' : null;
  if (!os) return;
  const card = $<HTMLAnchorElement>(`.dl-card[data-os="${os}"]`);
  if (!card) return;
  card.dataset.match = '';
  const name = card.querySelector('.dl-name')?.textContent ?? '';
  for (const a of $$<HTMLAnchorElement>('[data-primary]')) {
    a.href = card.href;
    a.rel = 'nofollow';
    if (a.id === 'primary-download') a.textContent = `Download for ${name}`;
  }
})();

/* ---------- Local nav: appears once the hero title has scrolled away ---------- */
(() => {
  const nav = $('#lnav');
  const foot = $('.hero-foot');
  if (!nav || !foot) return;
  ScrollTrigger.create({
    trigger: foot,
    start: 'top 64px',
    onEnter: () => nav.setAttribute('data-on', ''),
    onLeaveBack: () => nav.removeAttribute('data-on'),
  });
})();

/* ---------- Scroll motion ---------- */
const mm = gsap.matchMedia();
mm.add({ motion: '(prefers-reduced-motion: no-preference)', still: '(prefers-reduced-motion: reduce)' }, (ctx) => {
  const { motion } = ctx.conditions as { motion: boolean; still: boolean };
  splitLanes(motion);
  if (!motion) return;

  // Hero: the word settles in, the octopus rises in front of it.
  const intro = gsap.timeline({ defaults: { ease: 'expo.out' } });
  intro
    .fromTo('.hero-word', { autoAlpha: 0, scale: 1.14 }, { autoAlpha: 1, scale: 1, duration: 1.8 })
    .fromTo('.hero-art', { autoAlpha: 0, y: 90 }, { autoAlpha: 1, y: 0, duration: 1.6 }, 0.25)
    .fromTo('.hero-floor', { autoAlpha: 0 }, { autoAlpha: 1, duration: 2 }, 0.5)
    .fromTo('.hero-foot > *', { autoAlpha: 0, y: 24 }, { autoAlpha: 1, y: 0, duration: 1.2, stagger: 0.08 }, 0.55);

  // Scrolling past the hero shrinks and dims the stage.
  gsap.to('.hero-stage', {
    scale: 0.86, yPercent: -8, autoAlpha: 0.3, ease: 'none',
    scrollTrigger: { trigger: '.hero', start: 'top top', end: 'bottom top', scrub: true },
  });

  // Everything marked .reveal rises 30px and fades in as it scrolls into view, tied to the scroll.
  for (const el of $$('.reveal')) {
    const siblings = el.parentElement ? $$(':scope > .reveal', el.parentElement) : [el];
    const k = Math.max(0, siblings.indexOf(el));
    gsap.fromTo(el, { y: 30, autoAlpha: 0 }, {
      y: 0, autoAlpha: 1, ease: 'power1.out',
      scrollTrigger: { trigger: el, start: `top ${96 - k * 2}%`, end: `top ${74 - k * 2}%`, scrub: 0.5 },
    });
  }

  // Tiles in a row share a top edge, so stagger them by index instead.
  for (const [k, el] of $$('.tile, .hl-card').entries()) {
    const i = Number(el.dataset.i ?? k % 6);
    gsap.fromTo(el, { y: 40, autoAlpha: 0 }, {
      y: 0, autoAlpha: 1, ease: 'power1.out',
      scrollTrigger: { trigger: el, start: `top ${100 - i * 2}%`, end: `top ${78 - i * 2}%`, scrub: 0.5 },
    });
  }

  // The app rises out of the bottom of the "Why" section.
  gsap.fromTo('.why-shot img', { yPercent: 45 }, {
    yPercent: 0, ease: 'none',
    scrollTrigger: { trigger: '.why-shot', start: 'top bottom', end: 'bottom 85%', scrub: true },
  });

  // Phone and computer drift at different speeds.
  gsap.fromTo('.fs-phone', { y: 120 }, {
    y: -10, ease: 'none',
    scrollTrigger: { trigger: '.family-shots', start: 'top bottom', end: 'bottom top', scrub: true },
  });
  gsap.fromTo('.fs-desk', { y: 60 }, {
    y: 0, ease: 'none',
    scrollTrigger: { trigger: '.family-shots', start: 'top bottom', end: 'bottom 70%', scrub: true },
  });

  // The product viewer stage scales up slightly as it arrives.
  gsap.fromTo('.pv-stage', { scale: 0.92 }, {
    scale: 1, ease: 'none',
    scrollTrigger: { trigger: '.pv-stage', start: 'top bottom', end: 'center center', scrub: true },
  });
});

/** Pinned: one thick bar splits into 8 lanes, then 64, while every lane fills. */
function splitLanes(motion: boolean) {
  const lanes = $$('.split-lanes i');
  const fills = lanes.map((l) => l.firstElementChild as HTMLElement);
  const count = $('#split-n');
  const unit = $('#split-unit');
  if (lanes.length < 2 || !count || !unit) return;
  const show = (n: number) => {
    if (count.textContent === String(n)) return;
    count.textContent = String(n);
    unit.textContent = n === 1 ? 'connection' : 'connections';
  };
  if (!motion) {
    gsap.set(lanes, { y: 0, scaleY: 1, clearProps: 'backgroundColor' });
    gsap.set(fills, { scaleX: 1 });
    show(64);
    return;
  }
  const pitch = () => lanes[1].offsetTop - lanes[0].offsetTop;
  const tl = gsap.timeline({
    scrollTrigger: {
      trigger: '.split', start: 'top top', end: '+=230%', pin: '.split-pin', scrub: 0.8, invalidateOnRefresh: true,
      onUpdate: (st) => show(st.progress < 0.3 ? 1 : st.progress < 0.6 ? 8 : 64),
    },
  });
  // Stacked tracks would add up to white, so they start almost clear and settle as they separate.
  tl.fromTo(lanes, { backgroundColor: 'rgba(255,255,255,0.004)' }, { backgroundColor: 'rgba(255,255,255,0.07)', duration: 1, ease: 'none' }, 1.4)
    .fromTo(lanes,
    { y: (i) => 31.5 * pitch() - i * pitch(), scaleY: 12 },
    { y: (i) => (Math.floor(i / 8) * 8 + 3.5) * pitch() - i * pitch(), scaleY: 6, duration: 1, ease: 'power2.inOut' }, 0.35)
    .to(lanes, { y: 0, scaleY: 1, duration: 1, ease: 'power2.inOut', stagger: { each: 0.004 } }, 1.7)
    .fromTo(fills, { scaleX: 0.03 }, {
      scaleX: 1, ease: 'none', duration: (i) => 2.2 + ((i * 37) % 17) / 17,
    }, 0.2);
}

/* ---------- Highlights gallery ---------- */
(() => {
  const section = $('.hl');
  const viewport = $('#hl-viewport');
  const track = $('.hl-track');
  const play = $<HTMLButtonElement>('#hl-play');
  if (!section || !viewport || !track || !play) return;
  const cards = $$('.hl-card', track);
  const dots = $$<HTMLButtonElement>('.aap-dot', section);
  let active = 0;

  const setActive = (i: number) => {
    active = i;
    cards.forEach((c, k) => c.toggleAttribute('data-active', k === i));
    dots.forEach((d, k) => (k === i ? d.setAttribute('aria-current', 'true') : d.removeAttribute('aria-current')));
  };
  const go = (i: number) => {
    const pad = parseFloat(getComputedStyle(track).paddingLeft);
    const left = cards[i].getBoundingClientRect().left - track.getBoundingClientRect().left - pad;
    viewport.scrollTo({ left, behavior: reduced() ? 'auto' : 'smooth' });
    setActive(i);
  };
  const pause = (on: boolean) => {
    section.toggleAttribute('data-paused', on);
    play.setAttribute('aria-label', on ? 'Play the highlights' : 'Pause the highlights');
  };

  setActive(0);
  if (reduced()) pause(true);

  // The active dot fills over five seconds; when it is full, move on.
  section.addEventListener('animationend', (e) => {
    if (!(e.target as Element).closest('.aap-dot') || section.hasAttribute('data-paused')) return;
    if (active < cards.length - 1) go(active + 1);
    else pause(true);
  });
  dots.forEach((d, i) => d.addEventListener('click', () => go(i)));
  play.addEventListener('click', () => {
    const resume = section.hasAttribute('data-paused');
    pause(!resume);
    if (resume && active === cards.length - 1) go(0);
  });

  // A visitor who swipes or scrolls the gallery takes over from the timer.
  const takeOver = () => pause(true);
  viewport.addEventListener('pointerdown', takeOver, { passive: true });
  viewport.addEventListener('wheel', (e) => { if (Math.abs(e.deltaX) > Math.abs(e.deltaY)) takeOver(); }, { passive: true });
  viewport.addEventListener('keydown', takeOver);
  let frame = 0;
  viewport.addEventListener('scroll', () => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(() => {
      const mid = viewport.getBoundingClientRect().left + viewport.clientWidth / 2;
      let best = 0, dist = Infinity;
      cards.forEach((c, k) => {
        const r = c.getBoundingClientRect();
        const d = Math.abs(r.left + r.width / 2 - mid);
        if (d < dist) { dist = d; best = k; }
      });
      if (best !== active) setActive(best);
    });
  }, { passive: true });

  // The timer only runs while the gallery is on screen.
  new IntersectionObserver(([entry]) => section.toggleAttribute('data-offscreen', !entry.isIntersecting), { threshold: 0.35 }).observe(viewport);
})();

/* ---------- Compare with ---------- */
(() => {
  const select = $<HTMLSelectElement>('#cmp-select');
  if (!select) return;
  select.addEventListener('change', () => {
    const next = $(`.cmp-set[data-for="${select.value}"]`);
    const current = $$('.cmp-set').find((s) => !s.hidden);
    if (!next || next === current) return;
    if (current) current.hidden = true;
    next.hidden = false;
    if (!reduced()) gsap.fromTo(next.children, { autoAlpha: 0, y: 14 }, { autoAlpha: 1, y: 0, duration: 0.5, ease: 'power3.out', stagger: 0.06 });
  });
})();

/* ---------- Product viewer ---------- */
(() => {
  const stage = $('#pv-stage');
  const pill = $('#pv-aap');
  if (!stage || !pill) return;
  const items = $$('.pv-item', pill);
  const caption = $('#pv-caption');
  const name = $('#pv-name');
  const dot = $('#pv-dot');

  // Opening one control closes the other; the pill morphs between the two widths.
  const open = (item: HTMLElement) => {
    const before = items.map((el) => el.getBoundingClientRect().width);
    for (const el of items) {
      const on = el === item;
      el.toggleAttribute('data-open', on);
      el.querySelector('.pv-head')?.setAttribute('aria-expanded', String(on));
    }
    if (reduced()) return;
    items.forEach((el, k) => {
      const after = el.getBoundingClientRect().width;
      if (Math.abs(after - before[k]) < 1) return;
      el.animate([{ width: `${before[k]}px` }, { width: `${after}px` }], { duration: 450, easing: 'cubic-bezier(0.77, 0, 0.175, 1)' });
      const body = el.querySelector('[data-open] .pv-body, .pv-head');
      body?.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 300, delay: 150, easing: 'ease-out', fill: 'backwards' });
    });
  };
  for (const item of items) item.querySelector('.pv-head')?.addEventListener('click', () => open(item));

  for (const sw of $$<HTMLButtonElement>('[data-theme-pick]', pill)) {
    sw.addEventListener('click', () => {
      const id = sw.dataset.themePick!;
      for (const other of $$('[data-theme-pick]', pill)) other.setAttribute('aria-checked', String(other === sw));
      for (const pic of $$('[data-theme-img]', stage)) pic.classList.toggle('on', pic.dataset.themeImg === id);
      if (name) name.textContent = sw.dataset.name ?? '';
      if (dot) dot.style.setProperty('--sw', getComputedStyle(sw).getPropertyValue('--sw'));
      if (caption) caption.textContent = `${sw.dataset.name}. One of 19 themes, from Lime to E-ink.`;
    });
  }
  for (const seg of $$<HTMLButtonElement>('[data-size-pick]', pill)) {
    seg.addEventListener('click', () => {
      for (const other of $$('[data-size-pick]', pill)) other.setAttribute('aria-checked', String(other === seg));
      stage.dataset.size = seg.dataset.sizePick!;
    });
  }
})();

/* ---------- Speed tabs ---------- */
(() => {
  const seg = $('#speed-seg');
  const lanesBox = $('#speed-lanes');
  const clock = $('#speed-clock');
  const cap = $('#speed-cap');
  const stage = $('.speed-stage');
  if (!seg || !lanesBox || !clock || !cap || !stage) return;
  const buttons = $$<HTMLButtonElement>('button', seg);
  const base = Number(buttons[0].dataset.s);
  const fmt = (s: number) => (s < 10 ? s.toFixed(1) : s.toFixed(0));
  let anims: Animation[] = [];
  let raf = 0;

  const run = (btn: HTMLButtonElement) => {
    const n = Number(btn.dataset.n);
    const s = Number(btn.dataset.s);
    buttons.forEach((b, k) => {
      b.setAttribute('aria-checked', String(b === btn));
      if (b === btn) seg.style.setProperty('--k', String(k));
    });
    cap.innerHTML = `<b>${n} connections.</b> Finished in ${fmt(s)} seconds${n === 8 ? ', the default.' : `, ${(base / s).toFixed(1)}× sooner than with 8.`}<sup><a href="#fn-1">1</a></sup>`;

    anims.forEach((a) => a.cancel());
    cancelAnimationFrame(raf);
    lanesBox.style.setProperty('--g', n > 32 ? '2px' : n > 16 ? '3px' : '6px');
    lanesBox.replaceChildren(...Array.from({ length: n }, () => {
      const i = document.createElement('i');
      i.append(document.createElement('b'));
      return i;
    }));
    const fills = $$('b', lanesBox);
    if (reduced()) {
      fills.forEach((f) => (f.style.transform = 'scaleX(1)'));
      clock.textContent = fmt(s);
      return;
    }
    // Replayed at double speed: the clock shows the measured seconds.
    const total = (s / 2) * 1000;
    anims = fills.map((f, k) => f.animate(
      [{ transform: 'scaleX(0)' }, { transform: 'scaleX(1)' }],
      { duration: total * (0.9 + ((k * 29) % 11) / 110), easing: 'linear', fill: 'forwards' },
    ));
    const t0 = performance.now();
    const tick = (t: number) => {
      const p = Math.min(1, (t - t0) / total);
      clock.textContent = fmt(p * s);
      if (p < 1) raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
  };

  buttons.forEach((b) => b.addEventListener('click', () => run(b)));
  // First run when the stage comes into view.
  const io = new IntersectionObserver(([e]) => {
    if (!e.isIntersecting) return;
    io.disconnect();
    run(buttons[buttons.length - 1]);
  }, { threshold: 0.5 });
  io.observe(stage);
})();

/* ---------- Control tiles paddles ---------- */
(() => {
  const vp = $('#ctl-viewport');
  const [prev, next] = $$<HTMLButtonElement>('.ctl .paddle');
  if (!vp || !prev || !next) return;
  const update = () => {
    prev.disabled = vp.scrollLeft < 4;
    next.disabled = vp.scrollLeft + vp.clientWidth > vp.scrollWidth - 4;
  };
  for (const b of [prev, next]) {
    b.addEventListener('click', () => vp.scrollBy({ left: Number(b.dataset.dir) * vp.clientWidth * 0.8, behavior: reduced() ? 'auto' : 'smooth' }));
  }
  vp.addEventListener('scroll', update, { passive: true });
  addEventListener('resize', update);
  update();
})();
