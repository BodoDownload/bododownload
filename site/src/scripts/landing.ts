import { connectionPaths } from '../lanes';

const $ = <T extends Element = HTMLElement>(sel: string, root: ParentNode = document) => root.querySelector<T>(sel);
const $$ = <T extends Element = HTMLElement>(sel: string, root: ParentNode = document) => [...root.querySelectorAll<T>(sel)];
const reduceQuery = matchMedia('(prefers-reduced-motion: reduce)');
const reduced = () => reduceQuery.matches;

const clamp = (n: number) => Math.max(0, Math.min(1, n));
const easing = 'cubic-bezier(.23, 1, .32, 1)';
function rise(el: Element, y: number, duration: number, delay = 0) {
  if (reduced()) return;
  el.animate([
    { transform: `translateY(${y}px)`, opacity: 0 },
    { transform: 'none', opacity: 1 },
  ], { duration, delay, easing, fill: 'backwards' });
}

/* Simulated queue, deliberately independent of the clipboard, filesystem and network. */
(() => {
  const demo = $('#demo')!;
  const all = $('#demo-all')!;
  const timeLabel = $('#demo-time')!;
  const unitLabel = $('#demo-unit')!;
  const rateLabel = $('#demo-rate')!;
  const sizeLabel = $('#demo-size')!;
  const stateLabel = $('#demo-state')!;
  const countLabel = $('#demo-count')!;
  const write = (el: HTMLElement, text: string) => {
    if (el.textContent !== text) el.textContent = text;
  };
  const sample = $('.demo-link')!;
  const slot = $('#sample-download')!;
  const rows = $$('.file-row', demo).map(el => ({
    get visible() { return !slot.inert || !slot.contains(el); },
    el, name: $('strong', el)!.textContent, size: Number(el.dataset.size),
    rate: Number(el.dataset.rate), progress: Number(el.dataset.start), playing: !reduced(),
    button: $('.row-action', el)!, percent: $('.file-percent', el)!,
    amount: $('.amount', el)!, speed: $('.rate', el)!, eta: $('.eta span', el)!,
  }));
  let timer = 0, last = 0, visible = false;
  const units = (mb: number) => mb >= 1000 ? (mb / 1000).toFixed(1) + ' GB' : Math.round(mb) + ' MB';
  const minutes = (seconds: number) => seconds < 60 ? '<1' : String(Math.ceil(seconds / 60));
  const setState = (el: HTMLElement, button: HTMLElement, playing: boolean, done: boolean, name: string) => {
    const state = playing ? undefined : done ? 'finished' : 'paused';
    if (el.dataset.state === state) return;
    if (state) el.dataset.state = state;
    else delete el.dataset.state;
    button.setAttribute('aria-label', (done ? 'Replay' : playing ? 'Pause' : 'Resume') + ' ' + name);
  };
  function paint() {
    let seconds = 0, speed = 0, total = 0, active = 0, unfinished = 0;
    for (const row of rows) {
      if (!row.visible) continue;
      const { el, progress, rate, size, playing } = row;
      const time = (1 - progress) * size / rate;
      if (progress < 1) unfinished++;
      total += progress * size;
      if (playing) { active++; speed += rate; seconds = Math.max(seconds, time); }
      el.style.setProperty('--progress', String(progress));
      write(row.percent, Math.floor(progress * 100) + '%');
      write(row.amount, units(progress * size) + ' / ' + units(size));
      write(row.speed, playing ? rate.toFixed(1) + ' MB/s' : progress === 1 ? 'Complete' : 'Paused');
      write(row.eta, time < 60 ? 'under a minute' : minutes(time) + ' min');
      setState(el, row.button, playing, progress === 1, row.name);
    }
    setState(all, all, !!active, !unfinished, 'all sample downloads');
    write(timeLabel, active ? minutes(seconds) : unfinished ? '–' : '✓');
    write(unitLabel, active ? 'min' : '');
    write(rateLabel, speed.toFixed(1) + ' MB/s');
    write(sizeLabel, units(total));
    write(stateLabel, active ? 'Downloading' : unfinished ? 'Paused' : 'Completed');
    write(countLabel, String(active || unfinished || rows.filter(r => r.visible).length));
    return active;
  }
  function update() {
    clearInterval(timer);
    if (!paint() || !visible || document.hidden) return;
    last = performance.now();
    timer = window.setInterval(() => {
      const now = performance.now();
      for (const row of rows) {
        if (!row.playing || !row.visible) continue;
        row.progress = Math.min(1, row.progress + (now - last) / 1000 * row.rate / row.size);
        if (row.progress === 1) row.playing = false;
      }
      last = now;
      if (!paint()) clearInterval(timer);
    }, 250);
  }
  for (const row of rows) row.button.addEventListener('click', () => {
    if (row.progress === 1) row.progress = 0;
    row.playing = !row.playing;
    update();
  });
  all.addEventListener('click', () => {
    const mode = all.dataset.state;
    for (const row of rows) {
      if (mode === 'finished') row.progress = 0;
      row.playing = !!mode && row.progress < 1;
    }
    update();
  });
  const extra = rows.find(row => slot.contains(row.el))!;
  // A centered card would move the button away from the pointer while growing.
  // Mobile browser controls resize the viewport mid-scroll. Only reset for a new layout.
  let width = innerWidth;
  window.addEventListener('resize', () => {
    if (width === innerWidth) return;
    width = innerWidth;
    demo.style.marginTop = '';
  });
  sample.addEventListener('click', () => {
    const add = slot.inert;
    if (add && !demo.style.marginTop) {
      const padding = parseFloat(getComputedStyle(demo.parentElement!).paddingTop);
      demo.style.marginTop = Math.max(0, demo.offsetTop - padding) + 'px';
    }
    slot.inert = !add;
    sample.setAttribute('aria-expanded', String(add));
    extra.playing = add;
    extra.progress = 0;
    $('span', sample)!.textContent = add ? 'Remove sample link' : 'Try a sample link';
    $('#sample-status')!.textContent = extra.name + (add ? ' added to the sample queue.' : ' removed from the sample queue.');
    update();
  });
  new IntersectionObserver(([e]) => { visible = e.isIntersecting; update(); }).observe(demo);
  document.addEventListener('visibilitychange', update);
  reduceQuery.addEventListener('change', () => {
    if (reduced()) { rows.forEach(row => row.playing = false); update(); }
  });
})();

/* Platform detection only affects the suggestion. All builds remain reachable. */
(() => {
  const ua = navigator.userAgent;
  const os = /Android/i.test(ua) ? 'android' : /Windows/i.test(ua) ? 'windows'
    : /Macintosh/i.test(ua) && navigator.maxTouchPoints < 2 ? 'macos'
    : /Linux.*(aarch64|arm64)/i.test(ua) ? 'linux' : null;
  if (!os) return;
  const card = $<HTMLAnchorElement>(`.dl-card[data-os="${os}"]`);
  const primary = $<HTMLAnchorElement>('#primary-download');
  if (!card || !primary) return;
  card.dataset.match = '';
  primary.href = card.href;
  primary.rel = 'nofollow';
  // Browsers report Intel on both Intel and Apple silicon Macs.
  const platform = os === 'macos' ? 'Apple silicon' : card.querySelector('.dl-name')!.textContent;
  $('span', primary)!.textContent = 'Download for ' + platform;
})();

(() => {
  const nav = $('#lnav')!;
  const explore = $<HTMLDetailsElement>('.explore')!;
  const close = () => { explore.open = false; };
  const hero = $('.hero')!;
  const sync = () => {
    const show = hero.getBoundingClientRect().bottom <= 1;
    nav.toggleAttribute('data-on', show);
    if (!show) close();
  };
  new IntersectionObserver(sync, { rootMargin: '-1px 0px 0px' }).observe(hero);
  sync();
  document.addEventListener('click', (e) => {
    if (e.target instanceof Element && !e.target.closest('.explore summary')) close();
  });
  document.addEventListener('focusin', (e) => {
    if (!explore.contains(e.target as Node)) close();
  });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && explore.open) {
      close();
      $('summary', explore)?.focus();
    }
  });
})();

/* ---------- Scroll motion ---------- */
(() => {
  if (!reduced()) {
    const reveals = new IntersectionObserver(entries => {
      for (const entry of entries) {
        if (!entry.isIntersecting || !entry.target.hasAttribute('data-pending')) continue;
        reveals.unobserve(entry.target);
        entry.target.removeAttribute('data-pending');
        rise(entry.target, 26, 650);
      }
    });
    // Never hide content that has already painted, including restored scroll positions.
    const upcoming = $$('.reveal').filter(el => el.getBoundingClientRect().top >= innerHeight);
    for (const el of upcoming) {
      el.setAttribute('data-pending', '');
      reveals.observe(el);
    }
    reduceQuery.addEventListener('change', () => {
      reveals.disconnect();
      for (const el of upcoming) el.removeAttribute('data-pending');
    }, { once: true });
  }

  const hero = $('.hero')!;
  const landscape = $('.landscape')!;
  const devices = $('.devices')!;
  const screens = $('.screens')!;
  const tall = matchMedia('(min-height: 551px)');
  const section = $('.split')!;
  const pin = $('.split-pin')!;
  const branches = $('#branches')!;
  const count = $('#split-n')!;
  const hint = $('#split-hint')!;
  const unit = $('#split-unit')!;
  const lines = $$<SVGPathElement>('.split-lanes path');
  let last = -1;
  const render = (p: number) => {
    if (p === last) return;
    last = p;
    const paths = connectionPaths(p);
    const n = paths.length;
    if (count.textContent !== String(n)) {
      count.textContent = String(n);
      unit.textContent = n === 1 ? 'connection' : 'connections';
      hint.textContent = n === 1 ? 'Scroll to split the file' : n === 8 ? 'Default setting' : n === 64 ? 'Maximum per file' : 'Keep scrolling to split again';
      branches.setAttribute('stroke-width', String(n === 1 ? 12 : 8 - Math.log2(n)));
    }
    lines.forEach((line, i) => {
      const d = paths[i] ?? '';
      if (line.getAttribute('d') !== d) line.setAttribute('d', d);
    });
    section.style.setProperty('--head', String(18 + p * 82) + '%');
  };

  // CSS handles pinning. Only recompute the SVG while its progress changes.
  let frame = 0;
  function draw() {
    frame = 0;
    if (reduced()) {
      landscape.style.transform = screens.style.transform = '';
      render(1);
      return;
    }
    const sky = hero.getBoundingClientRect();
    const stage = devices.getBoundingClientRect();
    const lanes = section.getBoundingClientRect();
    const range = lanes.height - pin.offsetHeight;
    const scale = clamp((innerHeight - stage.top) / (.45 * innerHeight + .5 * stage.height));
    landscape.style.transform = `translateY(${11 * clamp(-sky.top / sky.height)}%)`;
    screens.style.transform = `scale(${.93 + .07 * scale})`;
    render(tall.matches && range > 0 ? clamp(-lanes.top / range) : 1);
  }
  const schedule = () => { if (!frame) frame = requestAnimationFrame(draw); };
  const sync = () => {
    section.toggleAttribute('data-motion', !reduced() && tall.matches);
    if (reduced()) window.removeEventListener('scroll', schedule);
    else window.addEventListener('scroll', schedule, { passive: true });
    schedule();
  };
  reduceQuery.addEventListener('change', sync);
  tall.addEventListener('change', sync);
  window.addEventListener('resize', schedule);
  new ResizeObserver(schedule).observe(document.body);
  sync();
})();

/* ---------- Highlights gallery ---------- */
(() => {
  const section = $('.hl');
  const viewport = $('#hl-viewport');
  const track = $('.hl-track');
  const play = $<HTMLButtonElement>('#hl-play');
  if (!section || !viewport || !track || !play) return;
  // A phone loads a different hero. Fetch the wide artwork as the gallery approaches.
  const artwork = new IntersectionObserver(([entry]) => {
    if (entry.isIntersecting) {
      section.setAttribute('data-loaded', '');
      artwork.disconnect();
    }
  }, { rootMargin: '140px 0px' });
  artwork.observe(viewport);
  const cards = $$('.hl-card', track);
  const dots = $$<HTMLButtonElement>('.aap-dot', section);
  let active = 0;
  let target: number | undefined;

  const [prev, next] = $$<HTMLButtonElement>('.paddle', section);
  const setActive = (i: number) => {
    prev.disabled = i === 0;
    next.disabled = i === cards.length - 1;
    active = i;
    cards.forEach((c, k) => c.toggleAttribute('data-active', k === i));
    dots.forEach((d, k) => (k === i ? d.setAttribute('aria-current', 'true') : d.removeAttribute('aria-current')));
  };
  const go = (i: number) => {
    const pad = parseFloat(getComputedStyle(track).paddingLeft);
    const left = cards[i].getBoundingClientRect().left - track.getBoundingClientRect().left - pad;
    target = i;
    viewport.scrollTo({ left, behavior: reduced() ? 'instant' : 'smooth' });
    setActive(i);
  };
  const pause = (on: boolean) => {
    section.toggleAttribute('data-paused', on);
    play.setAttribute('aria-label', on ? 'Play the highlights' : 'Pause the highlights');
  };

  setActive(0);
  if (reduced()) pause(true);

  // Advance when the indicator has filled.
  section.addEventListener('animationend', (e) => {
    if (e.animationName !== 'dot-fill' || !dots[active].contains(e.target as Node) || section.hasAttribute('data-paused')) return;
    if (active < cards.length - 1) go(active + 1);
    else pause(true);
  });
  dots.forEach((d, i) => d.addEventListener('click', () => { pause(true); go(i); }));
  for (const button of [prev, next]) button.addEventListener('click', () => {
    pause(true);
    go(active + Number(button.dataset.dir));
  });
  play.addEventListener('click', () => {
    const resume = section.hasAttribute('data-paused');
    pause(!resume);
    if (resume && active === cards.length - 1) go(0);
  });

  // A horizontal swipe takes over from the timer.
  const takeOver = () => { target = undefined; pause(true); };
  // A vertical swipe past the gallery shouldn't pause it.
  viewport.addEventListener('pointerdown', () => { target = undefined; }, { passive: true });
  viewport.addEventListener('wheel', (e) => { if (Math.abs(e.deltaX) > Math.abs(e.deltaY)) takeOver(); }, { passive: true });
  viewport.addEventListener('keydown', (event) => {
    const delta = event.key === 'ArrowLeft' ? -1 : event.key === 'ArrowRight' ? 1 : 0;
    if (!delta) return;
    event.preventDefault();
    takeOver();
    go(Math.min(cards.length - 1, Math.max(0, active + delta)));
  });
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
      if (best === target) target = undefined;
      if (target === undefined && best !== active) { takeOver(); setActive(best); }
    });
  }, { passive: true });

  // The timer only runs while the gallery is on screen.
  let inView = false;
  const sync = () => section.toggleAttribute('data-offscreen', !inView || document.hidden);
  new IntersectionObserver(([entry]) => {
    inView = entry.intersectionRatio >= .35;
    sync();
  }, { threshold: .35 }).observe(viewport);
  document.addEventListener('visibilitychange', sync);
  reduceQuery.addEventListener('change', () => { if (reduced()) pause(true); });
})();

/* ---------- Compare with ---------- */
(() => {
  const report = $<HTMLDetailsElement>('.windows .report');
  const fold = report?.querySelector<HTMLButtonElement>('.fold');
  if (report && fold) {
    fold.hidden = false;
    fold.addEventListener('click', () => {
      report.open = false;
      $('summary', report)?.focus({ preventScroll: true });
      report.scrollIntoView({ block: 'center', behavior: 'instant' });
    });
  }
  for (const figure of $$('.benchmark')) {
    const scenario = $<HTMLSelectElement>('select', figure)!;
    const tests = $$('[data-test]', figure);
    const show = () => tests.forEach((test, i) => { test.hidden = i !== scenario.selectedIndex; });
    scenario.addEventListener('change', show);
    show();
  }
})();

/* Replay one measurement against the common 8-connection scale. */
(() => {
  const group = $('#speed-seg')!;
  const clock = $('#speed-clock')!;
  const caption = $('#speed-cap')!;
  const dial = $('.speed-dial')!;
  const buttons = $$<HTMLButtonElement>('button', group);
  const baseline = Number(buttons[0].dataset.s);
  let frame = 0;

  function run(btn: HTMLButtonElement) {
    observer.disconnect();
    dial.removeAttribute('data-waiting');
    cancelAnimationFrame(frame);
    const seconds = Number(btn.dataset.s);
    const n = btn.dataset.n;
    buttons.forEach((b) => b.setAttribute('aria-checked', String(b === btn)));
    dial.dataset.active = n;
    for (const arc of $$('.dial-ring', dial)) {
      arc.style.removeProperty('stroke-dasharray');
      arc.classList.toggle('selected', arc.dataset.ring === n);
    }
    caption.textContent = btn === buttons[0]
      ? '8 is the default. You can choose up to 64 connections per file.'
      : `${n} connections saved ${(baseline - seconds).toFixed(2)} seconds compared with 8.`;
    const ring = $(`[data-ring="${n}"]`, dial)!;
    const start = performance.now();
    const tick = (now: number) => {
      const elapsed = reduced() ? seconds : Math.min(seconds, Math.max(0, now - start) / 500);
      clock.textContent = elapsed.toFixed(2);
      ring.style.strokeDasharray = `${elapsed / baseline} 1`;
      if (elapsed < seconds) frame = requestAnimationFrame(tick);
      else delete dial.dataset.active;
    };
    tick(start);
  }
  const selected = buttons[buttons.length - 1];
  const observer = new IntersectionObserver(entries => {
    if (entries.some(e => e.intersectionRatio >= .6) && dial.hasAttribute('data-waiting')) run(selected);
  }, { threshold: .6 });
  if (!reduced() && dial.getBoundingClientRect().top >= innerHeight) {
    // Prepare the first frame while offscreen. Leave the static result intact without JS.
    dial.setAttribute('data-waiting', '');
    clock.textContent = '0.00';
    $('.dial-ring.selected', dial)!.style.strokeDasharray = '0 1';
    observer.observe(dial);
    reduceQuery.addEventListener('change', () => {
      if (dial.hasAttribute('data-waiting')) run(selected);
    }, { once: true });
  }
  buttons.forEach((btn) => btn.addEventListener('click', () => run(btn)));
})();


// One tab stop per set, with arrow keys to preview adjacent choices.
for (const group of $$('[role="radiogroup"]')) {
  const options = $$<HTMLButtonElement>('[role="radio"]', group);
  const sync = () => options.forEach((btn) => { btn.tabIndex = btn.getAttribute('aria-checked') === 'true' ? 0 : -1; });
  sync();
  group.addEventListener('click', sync);
  group.addEventListener('keydown', (event) => {
    const i = options.indexOf(event.target as HTMLButtonElement);
    const step = ['ArrowRight','ArrowDown'].includes(event.key) ? 1 : ['ArrowLeft','ArrowUp'].includes(event.key) ? -1 : 0;
    if (!step || i < 0) return;
    event.preventDefault();
    const btn = options[(i + step + options.length) % options.length];
    btn.focus({ preventScroll: true });
    btn.click();
  });
}

/* The sample settings only affect their own illustration. */
(() => {
  const limit = $('#limit')!;
  for (const choice of $$('[data-limit]',limit)) {
    choice.addEventListener('click', () => {
      const n = Number(choice.dataset.limit);
      for (const other of $$('[data-limit]', limit)) other.setAttribute('aria-checked', String(choice === other));
      limit.style.setProperty('--cap', String(n ? n / 100 : 1));
      $('#limit-number')!.textContent = n ? String(n) : '94.2';
    });
  }
  const [minus, plus] = $$<HTMLButtonElement>('.stepper button');
  const rows = $$('.queue-art .file-row');
  let count = 2;
  for (const button of [minus,plus]) {
    button.addEventListener('click', () => {
      count += button === plus ? 1 : -1;
      $('#at-once')!.textContent = $('#queue-count')!.textContent = String(count);
      rows.forEach((row,i) => row.toggleAttribute('data-queued', i >= count));
      minus.disabled = count <= 1;
      plus.disabled = count >= rows.length;
    });
  }
})();

(() => {
  const stage = $('#device-stage')!;
  const options = $$('[data-look-button]', stage);
  const pictures = $$('picture[data-look]', stage);
  let requested = stage.dataset.preview;
  for (const btn of options) {
    btn.addEventListener('click', async () => {
      const look = btn.dataset.lookButton;
      requested = look;
      if (look === stage.dataset.preview) return;
      // Keep both screens visible in the old theme until the new pair is ready.
      const next = pictures.filter(pic => pic.dataset.look === look);
      try {
        await Promise.all(next.map(pic => {
          const image = $<HTMLImageElement>('img', pic)!;
          image.loading = 'eager';
          return image.decode();
        }));
      } catch {
        return;
      }
      if (look !== requested || look === stage.dataset.preview) return;
      stage.dataset.preview = look;
      for (const option of options) option.setAttribute('aria-checked', String(btn === option));
      for (const pic of pictures) {
        pic.hidden = pic.dataset.look !== look;
      }
    });
  }
  const send = $<HTMLButtonElement>('#send-example')!;
  const receipt = $('.receipt')!;
  const status = $('.receiver span')!;
  const label = $('span', send)!;
  const packet = $('.handoff-line rect')!;
  send.addEventListener('click', () => {
    if (send.hasAttribute('aria-disabled')) return;
    receipt.classList.remove('is-sent');
    const arrive = () => {
      send.removeAttribute('aria-disabled');
      receipt.classList.add('is-sent');
      status.textContent = 'Link received';
      label.textContent = 'Send again';
      rise(receipt, -12, 320);
    };
    if (reduced()) { arrive(); return; }
    send.setAttribute('aria-disabled', 'true');
    label.textContent = 'Sending…';
    status.textContent = 'Office Mac';
    packet.animate([
      { transform: 'translateX(0)', opacity: 1 },
      { transform: 'translateX(115px)', opacity: 1 },
    ], { duration: 650, easing: 'ease-in-out' }).onfinish = arrive;
  });
})();
