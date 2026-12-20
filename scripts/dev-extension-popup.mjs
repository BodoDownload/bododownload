// Runs independently of popup.js so a network or storage failure cannot
// delay the native bridge. Keep these checks aligned with dev_feed.rs.
const repo = 1494130157;
const project = 'BodoDownload/bododownload';
const limit = 256 * 1024;
const positive = n => Number.isSafeInteger(n) && n > 0;

async function github(path) {
  const url = `https://api.github.com/repos/${project}/actions/${path}`;
  const response = await fetch(url, {
    mode: 'cors', credentials: 'omit', referrerPolicy: 'no-referrer',
    redirect: 'error', cache: 'no-store', signal: AbortSignal.timeout(8000)
  });
  if (response.status !== 200 || response.url !== url || Number(response.headers.get('content-length')) > limit) {
    throw new Error('Unexpected GitHub response');
  }
  const data = await response.arrayBuffer();
  if (data.byteLength > limit) throw new Error('Oversized GitHub response');
  return JSON.parse(new TextDecoder().decode(data));
}

async function latest(current) {
  const { workflow_runs } = await github('workflows/package.yml/runs?branch=development&event=push&status=success&per_page=5');
  const run = workflow_runs.filter(r =>
    r.repository?.id === repo && r.head_repository?.id === repo &&
    r.path === '.github/workflows/package.yml' && r.head_branch === 'development' &&
    r.event === 'push' && r.status === 'completed' && r.conclusion === 'success' &&
    positive(r.id) && positive(r.run_number) && r.run_number > current &&
    typeof r.head_sha === 'string' && /^[a-fA-F0-9]{40}$/.test(r.head_sha)
  ).sort((a, b) => b.run_number - a.run_number)[0];
  if (!run) return null;

  const { artifacts } = await github(`runs/${run.id}/artifacts`);
  const matches = artifacts.filter(a => a.name === 'bododownload-browser-extension');
  if (matches.length !== 1) return null;
  const { id, workflow_run: origin, size_in_bytes, expired, digest } = matches[0];
  if (!positive(id) || origin?.id !== run.id || origin.repository_id !== repo ||
      origin.head_repository_id !== repo || origin.head_sha !== run.head_sha ||
      origin.head_branch !== run.head_branch || expired !== false ||
      !positive(size_in_bytes) || size_in_bytes > 128 * 1024 * 1024 ||
      typeof digest !== 'string' || !/^sha256:[a-fA-F0-9]{64}$/.test(digest)) return null;
  return { build: run.run_number, run: run.id };
}

async function check() {
  const card = document.querySelector('#dev-update');
  const current = Number(card.dataset.build);
  if (!positive(current)) return;
  const store = chrome.storage.session;
  const { devUpdate } = await store.get('devUpdate');
  const now = Date.now();
  const interval = 30 * 60 * 1000;
  let offer = devUpdate?.offer;
  if (devUpdate?.current !== current || !positive(devUpdate.until) ||
      devUpdate.until <= now || devUpdate.until > now + interval) {
    // Back off even if the popup closes before the request completes.
    await store.set({ devUpdate: { current, until: now + 60_000 } });
    offer = await latest(current);
    await store.set({ devUpdate: { current, until: now + interval, offer } });
  }
  if (!positive(offer?.run) || !positive(offer.build) || offer.build <= current) return;
  card.querySelector('span').textContent = `Dev build ${offer.build} is available`;
  card.querySelector('a').href = `https://github.com/${project}/actions/runs/${offer.run}`;
  card.hidden = false;
}

check().catch(() => {});
