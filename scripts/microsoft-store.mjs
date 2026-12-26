// Update an existing Win32 Store listing using the MSI/EXE submission API.
// https://learn.microsoft.com/windows/apps/publish/store-submission-api
import { setTimeout as sleep } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const repository = 'BodoDownload/bododownload';
const downloads = `https://github.com/${repository}/releases/download/`;
const store = 'https://api.store.microsoft.com';
const guid = /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i;

class ActiveSubmission extends Error {}

function windowsPackage({ packages }) {
  const matches = packages?.filter(p => p.packageType?.toLowerCase() === 'exe' &&
    p.architectures?.length === 1 && p.architectures[0].toUpperCase() === 'X64');
  const pkg = matches?.[0];
  if (matches?.length !== 1 || !pkg.packageId?.trim() || !pkg.packageUrl?.startsWith(downloads)) {
    throw new Error('Expected exactly one BodoDownload x64 EXE from GitHub Releases in Partner Center');
  }
  if (pkg.isSilentInstall !== false || !pkg.installerParameters?.split(/\s+/).includes('/S')) {
    throw new Error('Configure the NSIS silent installation argument /S in Partner Center');
  }
  return pkg;
}

export async function submit(tag, env, { request = fetch, wait = sleep, log = console.log } = {}) {
  try {
    await update(tag, env, request, wait, log);
  } catch (error) {
    if (!(error instanceof ActiveSubmission)) throw error;
    log(`::notice::Microsoft Store submission ${error.message} is active. Deferring ${tag} until a later run.`);
  }
}

async function storeClient(env, request, tag) {
  const setting = (name, pattern) => {
    const key = 'MICROSOFT_STORE_' + name;
    if (!env[key]?.trim() || (pattern && !pattern.test(env[key]))) throw new Error(`Missing or invalid ${key}`);
    return env[key];
  };
  const product = setting('PRODUCT_ID', guid);
  const seller = setting('SELLER_ID', /^[\w-]+$/);
  const tenant = setting('TENANT_ID', guid);
  const client = setting('CLIENT_ID', guid);
  const secret = setting('CLIENT_SECRET');

  // Never follow redirects on calls carrying the Entra secret or Store token.
  async function json(url, options = {}) {
    const response = await request(url, { redirect: 'error', signal: AbortSignal.timeout(15000), ...options });
    const context = `${options.method ?? 'GET'} ${url}`;
    if (!response.ok) {
      const correlation = response.headers.get('X-Correlation-ID');
      throw new Error(`${context} failed (HTTP ${response.status})` + (correlation ? ` correlation ${correlation}` : ''));
    }
    return response.json().catch(() => { throw new Error(`${context} returned invalid JSON`); });
  }

  const packageUrl = tag && `${downloads}${tag}/bododownload-${tag}-windows-x64-store-setup.exe`;
  if (tag) {
    // Verify the versioned signed asset is public. A retry must never roll back a newer release.
    // Only GitHub gets this token. It avoids the small anonymous quota that hosted runners share.
    const headers = env.GH_TOKEN?.trim() ? { Authorization: 'Bearer ' + env.GH_TOKEN.trim() } : undefined;
    const release = await json(`https://api.github.com/repos/${repository}/releases/latest`, { headers });
    const asset = release?.assets?.find(a => a.browser_download_url === packageUrl);
    if (release?.tag_name !== tag || asset?.state !== 'uploaded' || !(asset.size > 0)) {
      throw new Error(`Latest public release must contain ${packageUrl}`);
    }
  }

  const token = await json(`https://login.microsoftonline.com/${tenant}/oauth2/v2.0/token`, {
    method: 'POST',
    body: new URLSearchParams({
      grant_type: 'client_credentials', client_id: client, client_secret: secret, scope: store + '/.default',
    }),
  });
  if (!token?.access_token?.trim()) throw new Error('Microsoft Entra returned no access token');

  async function api(path, method = 'GET', body) {
    const result = await json(`${store}/submission/v1/product/${product}/${path}`, {
      method,
      headers: {
        Authorization: 'Bearer ' + token.access_token,
        'X-Seller-Account-Id': seller,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify(body),
    });
    const data = result?.responseData;
    if (data?.ongoingSubmissionId?.trim()) throw new ActiveSubmission(data.ongoingSubmissionId);
    const errors = result?.errors?.filter(e => e.code?.toLowerCase() !== 'warning') ?? [];
    if (result?.isSuccess !== true || !data || typeof data !== 'object' || Array.isArray(data) || errors.length) {
      throw new Error(`Store ${method} ${path} failed. ${errors.map(e => e.code + ' ' + e.message).join(', ')}`);
    }
    return data;
  }

  return { api, packageUrl };
}

export async function microsoftReview(env, request = fetch) {
  const store = 'Microsoft Store';
  const product = env.MICROSOFT_STORE_PRODUCT_ID;
  if (['CLIENT_SECRET', 'CLIENT_ID', 'TENANT_ID', 'SELLER_ID'].every(key => !env['MICROSOFT_STORE_' + key])) {
    if (!product) return { store, clear: true, state: 'not configured, excluded' };
    // Setup starts with the product ID, which adds the offline installer to the next release.
    // The first publication needs that installer before the API can be connected.
    if (guid.test(product)) {
      return { store, clear: true, state: 'product set, API not connected, check Partner Center by hand' };
    }
  }
  try {
    const { api } = await storeClient(env, request);
    const draft = await api('status');
    if (draft.ongoingSubmissionId !== '' || draft.isReady !== true) throw new Error('Unknown Partner Center status');
    return { store, clear: true, state: 'no ongoing submission' };
  } catch (error) {
    if (!(error instanceof ActiveSubmission)) throw error;
    return { store, clear: false, waiting: true, state: 'submission in progress' };
  }
}

async function update(tag, env, request, wait, log) {
  if (!/^v(0|[1-9]\d{0,3})\.(0|[1-9]\d{0,2})\.(0|[1-9]\d{0,2})$/.test(tag)) {
    throw new Error('Usage: node scripts/microsoft-store.mjs vX.Y.Z');
  }
  const { api, packageUrl } = await storeClient(env, request, tag);
  const draft = await api('status');
  if (typeof draft.isReady !== 'boolean') throw new Error('Unknown Partner Center draft status');
  const pkg = windowsPackage(await api('packages'));
  if (pkg.packageUrl === packageUrl) {
    log(`::warning::Partner Center already references ${tag}. Skipping duplicate. Check the draft and submission history to confirm publication.`);
    return;
  }
  if (!draft.isReady) throw new Error('Partner Center draft is not ready');

  // A PUT replaces every package. Patch only the installer URL, retaining the listing's settings.
  const path = 'packages/' + encodeURIComponent(pkg.packageId);
  await api(path, 'PATCH', { packageUrl });
  const commit = await api('packages/commit', 'POST');
  if (!commit.pollingUrl) throw new Error('Store did not return a package upload status URL');
  for (let attempt = 1; ; attempt++) {
    const { isReady } = await api('status');
    if (typeof isReady !== 'boolean') throw new Error('Unknown Store package upload status');
    log(`Store package ${tag}, check ${attempt}, ready = ${isReady}`);
    // Inspect the actual package if readiness stalls and once more before submitting.
    if (isReady || attempt > 1) {
      const updated = windowsPackage(await api('packages'));
      if (updated.packageId !== pkg.packageId || updated.packageUrl !== packageUrl) {
        throw new Error('Partner Center draft changed before submission');
      }
    }
    if (isReady) break;
    if (attempt === 60) throw new Error('Store package upload timed out. Check the Partner Center draft.');
    await wait(10000);
  }

  const { submissionId } = await api('submit', 'POST');
  if (!submissionId?.trim()) throw new Error('Missing submission ID. Check Partner Center before retrying.');
  log(`Submitted ${tag} to Microsoft Store (submission ${submissionId}).`);
  const status = await api(`submission/${encodeURIComponent(submissionId)}/status`);
  if (status.hasFailed !== false || !['INPROGRESS', 'PUBLISHED'].includes(status.publishingStatus)) {
    throw new Error(`Check Store submission ${submissionId} in Partner Center (${status.publishingStatus ?? 'unknown'})`);
  }
  log(`Microsoft Store submission ${submissionId} is ${status.publishingStatus}.`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv.length !== 3) throw new Error('Usage: node scripts/microsoft-store.mjs vX.Y.Z');
  await submit(process.argv[2], process.env);
}
