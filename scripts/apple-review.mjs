// One review per Apple platform. Retries only select the matching release upload.
import { execFileSync } from 'node:child_process';
import { createPrivateKey, sign } from 'node:crypto';
import { appendFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { notesSince } from './whats-new.mjs';

const app = '6847893656';
const bundleId = 'com.bododownload.client';
const platforms = { ios: 'IOS', macos: 'MAC_OS' };
const resource = (type, id) => ({ data: { type, id } });
const appLink = resource('apps', app);

function check(value, message) {
  if (!value) throw new Error(message);
}

// Apple gave no usable answer. A write may still have been applied, so read Apple's state again.
export class Unavailable extends Error {}

// Split the Android version code into Apple's 4.2.2 digit fields. Add one
// to the first field because CFBundleVersion may not start with zero.
export function buildNumber(version) {
  check(/^(0|[1-9]\d{0,3})(\.(0|[1-9]\d{0,2})){2}$/.test(version), 'Use a numeric X.Y.Z version');
  const code = version.split('.').reduce((n, part) => n * 1000 + Number(part), 0);
  check(code < 99990000, 'Release exceeds CFBundleVersion capacity');
  return [1 + Math.floor(code / 10000), Math.floor(code / 100) % 100, code % 100].join('.');
}

export function connect({ ASC_KEY_ID: kid, ASC_ISSUER_ID: iss, ASC_KEY_BASE64 }, send = fetch) {
  check(kid && iss && ASC_KEY_BASE64, 'Configure ASC_KEY_ID, ASC_ISSUER_ID and ASC_KEY_BASE64');
  const key = createPrivateKey(Buffer.from(ASC_KEY_BASE64, 'base64'));
  check(key.asymmetricKeyDetails?.namedCurve === 'prime256v1', 'Expected an App Store Connect ES256 key');
  const encode = value => Buffer.from(JSON.stringify(value)).toString('base64url');
  return async (method, path, options = {}) => {
    const url = new URL('https://api.appstoreconnect.apple.com/v1/' + path);
    if (method === 'GET') url.search = new URLSearchParams(options);
    const iat = Math.floor(Date.now() / 1000);
    const claims = { iss, iat, exp: iat + 120, aud: 'appstoreconnect-v1' };
    const data = encode({ alg: 'ES256', kid, typ: 'JWT' }) + '.' + encode(claims);
    const signature = sign('sha256', Buffer.from(data), { key, dsaEncoding: 'ieee-p1363' });
    const failed = message => { throw new Unavailable(method + ' ' + path + ' ' + message); };
    const response = await send(url, {
      method,
      headers: { Authorization: 'Bearer ' + data + '.' + signature.toString('base64url'), 'Content-Type': 'application/json' },
      body: method === 'GET' ? undefined : JSON.stringify({ data: options }),
      redirect: 'error',
      signal: AbortSignal.timeout(20000),
    }).catch(() => failed('got no answer from Apple'));
    const text = await response.text().catch(() => failed('got an incomplete answer from Apple'));
    // A gateway error can be an HTML page.
    let payload;
    try { payload = JSON.parse(text); } catch { payload = {}; }
    if (!response.ok) {
      const errors = payload?.errors?.map(e => [e.code, e.detail || e.title].join(' ')).join(' / ');
      const message = 'returned ' + response.status + ' ' + (errors || 'from Apple');
      if (response.status >= 500) failed(message);
      throw new Error(method + ' ' + path + ' ' + message);
    }
    check(payload?.data && !payload.links?.next, 'Incomplete App Store Connect response for ' + path);
    return payload;
  };
}

async function verifyListing(api) {
  const listing = await api('GET', 'apps/' + app);
  check(listing.data.id === app && listing.data.attributes.bundleId === bundleId, 'Unexpected Apple app or bundle ID');
}

// Is this the draft that an interrupted run left for the latest public release? It must be the only
// version beside the live one and hold that release's exact build. An open submission may hold
// nothing else. Another version, another build or an actual review never matches.
async function interrupted(api, release, { data, included }, reviews) {
  const current = data.filter(v => v.attributes.appVersionState !== 'REPLACED_WITH_NEW_VERSION');
  const drafts = current.filter(v => v.attributes.appVersionState !== 'READY_FOR_DISTRIBUTION');
  const [draft] = drafts;
  if (current.length !== 2 || drafts.length !== 1 || !editable.includes(draft.attributes.appVersionState)
      || draft.attributes.versionString !== release) return false;
  const link = draft.relationships?.build?.data;
  const build = link && included?.find(r => r.type === 'builds' && r.id === link.id);
  if (build?.attributes.version !== buildNumber(release)) return false;
  if (!reviews.length) return true;
  if (reviews.length !== 1 || reviews[0].attributes.state !== 'READY_FOR_REVIEW') return false;
  const { data: items } = await api('GET', 'reviewSubmissions/' + reviews[0].id + '/items', { include: 'appStoreVersion' });
  return items.length === 0 || (items.length === 1 && items[0].relationships?.appStoreVersion?.data?.id === draft.id);
}

const reviewing = ['WAITING_FOR_REVIEW', 'IN_REVIEW', 'ACCEPTED', 'PENDING_APPLE_RELEASE', 'PROCESSING_FOR_DISTRIBUTION'];

// Inspect both platform records, including any new version alongside the live one.
// An upload marked VALID only passed processing. It says nothing about App Review.
// `waiting` means Apple alone has the next move. A rejection, a draft or a version that waits for
// the developer is never waiting. With the latest public release, also name the platform whose
// interrupted draft can be resumed. Neither platform is clear.
export async function appleReviews(api, release) {
  await verifyListing(api);
  return Promise.all(Object.entries(platforms).map(async ([name, platform]) => {
    const versions = await api('GET', 'apps/' + app + '/appStoreVersions', {
      'filter[platform]': platform, 'fields[appStoreVersions]': 'platform,versionString,appVersionState', limit: 200,
      ...release && { 'fields[appStoreVersions]': 'platform,versionString,appVersionState,build',
        include: 'build', 'fields[builds]': 'version' },
    });
    const { data } = versions;
    check(Array.isArray(data) && data.every(v => v.attributes.platform === platform),
      'Unexpected Apple platform response');
    const states = data.map(v => v.attributes.appVersionState).filter(s => s !== 'REPLACED_WITH_NEW_VERSION');
    // A submission can contain review items other than a new app version.
    const { data: reviews } = await api('GET', 'apps/' + app + '/reviewSubmissions', {
      'filter[platform]': platform, 'fields[reviewSubmissions]': 'platform,state',
      'filter[state]': 'READY_FOR_REVIEW,WAITING_FOR_REVIEW,IN_REVIEW,UNRESOLVED_ISSUES,CANCELING,COMPLETING',
    });
    check(Array.isArray(reviews) && reviews.every(r => r.attributes.platform === platform),
      'Unexpected Apple submission response');
    const next = states.filter(s => s !== 'READY_FOR_DISTRIBUTION');
    const open = reviews.map(r => r.attributes.state);
    const result = {
      store: platform,
      waiting: states.length > 0 && states.length - next.length <= 1 && next.length <= 1 && next.length + open.length > 0
        && next.every(s => reviewing.includes(s)) && open.every(s => ['WAITING_FOR_REVIEW', 'IN_REVIEW', 'COMPLETING'].includes(s)),
      clear: states.length === 1 && states[0] === 'READY_FOR_DISTRIBUTION' && !reviews.length,
      state: [...states, ...open].join(', ') || 'no current version',
    };
    if (!result.clear && release && await interrupted(api, release, versions, reviews)) result.resume = name;
    return result;
  }));
}

function upload(platform, version, build) {
  const work = join(process.env.RUNNER_TEMP, 'apple-review');
  mkdirSync(work, { mode: 0o700 });
  const file = join(work, platform === 'ios' ? 'BodoDownload.ipa' : 'BodoDownload.pkg');
  const key = join(work, 'AuthKey.p8');
  const env = { ...process.env, MAC_APP_STORE_ID: app };
  for (const name of Object.keys(env)) if (name.startsWith('ASC_')) delete env[name];
  try {
    execFileSync('python3', ['-B', 'scripts/apple-review-build.py', platform, version, build, file], { env, stdio: 'inherit' });
    for (const name of Object.keys(env)) if (name.startsWith('APPLE_') || name.startsWith('MAC_INSTALLER_')) delete env[name];
    execFileSync('git', ['diff', '--exit-code', '--', 'Cargo.lock', 'pnpm-lock.yaml'], { env, stdio: 'inherit' });
    writeFileSync(key, Buffer.from(process.env.ASC_KEY_BASE64, 'base64'), { mode: 0o600 });
    for (const action of ['--validate-app', '--upload-package']) {
      execFileSync('xcrun', ['altool', action, file, '--api-key', process.env.ASC_KEY_ID,
        '--api-issuer', process.env.ASC_ISSUER_ID, '--p8-file-path', key], { env, stdio: 'inherit' });
    }
  } finally {
    rmSync(key, { force: true });
    rmSync(file, { force: true });
  }
}

async function findBuild(api, platform, version, build) {
  const { data, included } = await api('GET', 'builds', {
    'filter[app]': app, 'filter[preReleaseVersion.platform]': platform,
    'filter[preReleaseVersion.version]': version, 'filter[version]': build, include: 'preReleaseVersion',
  });
  check(Array.isArray(data) && data.length <= 1, 'Expected at most one matching Apple build');
  if (data.length) {
    const record = data[0];
    const release = included?.find(r => r.id === record.relationships.preReleaseVersion.data.id);
    const { version: number, processingState, expired } = record.attributes;
    check(number === build && release?.attributes.platform === platform && release.attributes.version === version,
      'Apple returned a different platform, release or build');
    check(!expired && ['PROCESSING', 'VALID'].includes(processingState), 'Unusable Apple build, state ' + processingState);
    if (processingState === 'VALID') return { record, state: processingState };
  }

  // The delivery record can precede the build and carries processing errors.
  const uploads = await api('GET', 'apps/' + app + '/buildUploads', {
    'filter[cfBundleVersion]': build, 'filter[cfBundleShortVersionString]': version, 'filter[platform]': platform,
  });
  check(Array.isArray(uploads.data) && uploads.data.length <= 1, 'Ambiguous Apple upload record');
  if (!uploads.data.length) return { state: data.length ? 'PROCESSING' : 'ABSENT' };
  const delivery = uploads.data[0].attributes;
  check(delivery.platform === platform && delivery.cfBundleShortVersionString === version && delivery.cfBundleVersion === build,
    'Apple returned a different upload');
  const { state, errors } = delivery.state;
  check(['PROCESSING', 'COMPLETE'].includes(state), 'Apple upload state ' + state + ' ' + JSON.stringify(errors || []));
  return { state };
}

async function configureEncryption(api, build, env) {
  const answer = env.APPLE_USES_NON_EXEMPT_ENCRYPTION === 'true';
  const current = build.attributes.usesNonExemptEncryption;
  check(current == null || current === answer, 'The uploaded build conflicts with the approved export compliance answer');
  const update = { type: 'builds', id: build.id, attributes: { usesNonExemptEncryption: answer } };
  if (env.APPLE_ENCRYPTION_DECLARATION_ID) {
    check(answer, 'Only use a declaration ID with an approved non-exempt encryption answer');
    const id = env.APPLE_ENCRYPTION_DECLARATION_ID;
    const declarations = await api('GET', 'apps/' + app + '/appEncryptionDeclarations', { limit: 200 });
    check(declarations.data.some(d => d.id === id && d.attributes.appEncryptionDeclarationState === 'APPROVED'),
      'Expected an approved encryption declaration for BodoDownload');
    update.relationships = { appEncryptionDeclaration: resource('appEncryptionDeclarations', id) };
  }
  if (current == null || update.relationships) await api('PATCH', 'builds/' + build.id, update);
}

async function setNotes(api, version, notes) {
  const path = 'appStoreVersions/' + version.id + '/appStoreVersionLocalizations';
  const { data } = await api('GET', path, { limit: 200 });
  check(data.length, 'The store version has no localizations');
  check(notes?.trim(), 'Configure APPLE_WHATS_NEW for updates');
  for (const locale of data) {
    // A draft renamed for a newer build carries the old text, so replace any that differs.
    if (locale.attributes.whatsNew?.trim() === notes.trim()) continue;
    await api('PATCH', 'appStoreVersionLocalizations/' + locale.id, {
      type: 'appStoreVersionLocalizations', id: locale.id, attributes: { whatsNew: notes.trim() },
    });
  }
}

// The reviewer's notes ship from store/review-notes, like the build. The contact stays in
// App Store Connect: a new version copies it from the version the store shows.
export function reviewDetail(platform, read = file => readFileSync(new URL('../store/review-notes/' + file, import.meta.url), 'utf8')) {
  const notes = read(platform === 'IOS' ? 'ios.txt' : 'macos.txt').trim();
  check(notes && notes.length <= 4000, 'Review notes must be 1 to 4000 characters');
  return { notes, demoAccountRequired: false };
}

const contactFields = ['contactFirstName', 'contactLastName', 'contactPhone', 'contactEmail'];
const reviewDetailOf = (api, version) => api('GET', 'appStoreVersions/' + version.id + '/appStoreReviewDetail')
  .then(reply => reply?.data ?? null, error => {
    if (error instanceof Unavailable) throw error;
    return null;
  });

async function setReviewDetail(api, platform, version, previous) {
  const attributes = reviewDetail(platform);
  const current = await reviewDetailOf(api, version);
  if (current) {
    if (Object.entries(attributes).some(([key, value]) => current.attributes[key] !== value)) {
      await api('PATCH', 'appStoreReviewDetails/' + current.id,
        { type: 'appStoreReviewDetails', id: current.id, attributes });
    }
    return;
  }
  const earlier = previous && await reviewDetailOf(api, previous);
  for (const key of contactFields) if (earlier?.attributes[key]) attributes[key] = earlier.attributes[key];
  await api('POST', 'appStoreReviewDetails', { type: 'appStoreReviewDetails', attributes,
    relationships: { appStoreVersion: resource('appStoreVersions', version.id) } });
}

async function submit(api, platform, version, build, progress) {
  const drafts = await api('GET', 'apps/' + app + '/reviewSubmissions', {
    'filter[platform]': platform, 'filter[state]': 'READY_FOR_REVIEW',
  });
  check(drafts.data.length <= 1, 'Multiple draft submissions exist. Refusing to select one');
  const draft = drafts.data[0] ?? (await api('POST', 'reviewSubmissions', {
    type: 'reviewSubmissions', attributes: { platform }, relationships: { app: appLink },
  })).data;
  check(draft.attributes.state === 'READY_FOR_REVIEW' && draft.attributes.platform === platform,
    'Unexpected Apple submission state or platform');
  const path = 'reviewSubmissions/' + draft.id;
  const items = async () => (await api('GET', path + '/items', { include: 'appStoreVersion' })).data;
  let entries = await items();
  if (entries.length === 0) {
    await api('POST', 'reviewSubmissionItems', {
      type: 'reviewSubmissionItems',
      relationships: {
        reviewSubmission: resource('reviewSubmissions', draft.id),
        appStoreVersion: resource('appStoreVersions', version.id),
      },
    });
    entries = await items();
  }
  check(entries.length === 1 && entries[0].relationships?.appStoreVersion?.data?.id === version.id,
    'Refusing to submit a draft with missing or unrelated review items');
  const link = await api('GET', 'appStoreVersions/' + version.id + '/relationships/build');
  check(link.data.id === build.id, 'The review draft no longer has the expected build');
  progress.submission = draft.id;
  const { data } = await api('PATCH', path, {
    type: 'reviewSubmissions', id: draft.id, attributes: { submitted: true },
  });
  return confirmed(draft.id, data);
}

function confirmed(id, data) {
  check(data.id === id && ['WAITING_FOR_REVIEW', 'IN_REVIEW'].includes(data.attributes.state),
    'Apple did not confirm review submission. State ' + data.attributes.state);
  return { status: 'submitted', detail: 'Review ' + data.id + ' is ' + data.attributes.state };
}

const submitted = ['WAITING_FOR_REVIEW', 'IN_REVIEW', 'ACCEPTED', 'PENDING_APPLE_RELEASE',
  'PENDING_DEVELOPER_RELEASE', 'PROCESSING_FOR_DISTRIBUTION', 'READY_FOR_DISTRIBUTION'];
const editable = ['PREPARE_FOR_SUBMISSION', 'READY_FOR_REVIEW'];

async function review(api, platform, version, build, env, notesFor, progress) {
  // The answer to an earlier submit was lost. Ask for that submission before starting another one.
  if (progress.submission) {
    const { data } = await api('GET', 'reviewSubmissions/' + progress.submission);
    if (data.attributes.state !== 'READY_FOR_REVIEW') return confirmed(progress.submission, data);
  }
  const states = [...submitted, ...editable, 'DEVELOPER_REJECTED', 'REJECTED', 'INVALID_BINARY',
    'METADATA_REJECTED', 'WAITING_FOR_EXPORT_COMPLIANCE'];
  const { data } = await api('GET', 'apps/' + app + '/appStoreVersions', {
    'filter[platform]': platform, 'filter[appVersionState]': states.join(','), include: 'build', limit: 200,
  });
  check(data.length && data.every(v => v.attributes.platform === platform && states.includes(v.attributes.appVersionState)),
    'Missing or unknown Apple platform version. Complete the initial App Store listing');
  const released = data.find(v => v.attributes.appVersionState === 'READY_FOR_DISTRIBUTION');
  const active = data.filter(v => v !== released);
  check(active.length <= 1, 'Ambiguous active store version');
  let target = data.find(v => v.attributes.versionString === version);
  // Apple creates an initial version with the platform record. Keep its
  // prepared metadata when the first CI release has a different version.
  if (!target && !released && active[0]?.attributes.appVersionState === 'PREPARE_FOR_SUBMISSION'
      && active[0].relationships.build.data === null) target = active[0];
  if (target) {
    const state = target.attributes.appVersionState;
    const linked = target.relationships.build.data;
    check(linked === null || linked?.id === build.id, 'Cannot confirm the current build on this version');
    check(target.attributes.reviewType !== 'NOTARIZATION', 'This draft is for notarization only');
    if (submitted.includes(state)) {
      check(linked, 'Cannot confirm the build already submitted for review');
      return { status: 'already-submitted', detail: 'App version state is ' + state };
    }
    check(editable.includes(state), 'Resolve App Store Connect version state ' + state);
  } else if (active.length) {
    const { versionString, appVersionState } = active[0].attributes;
    const reason = 'Apple version ' + versionString + ' is ' + appVersionState;
    check(submitted.includes(appVersionState), reason + '. Refusing to replace another draft or rejected version');
    return { status: 'deferred', detail: reason + '. Apple requires distribution before another version can enter review' };
  }

  if (!target) check(env.APPLE_WHATS_NEW?.trim(), 'Configure APPLE_WHATS_NEW before creating an update');
  await configureEncryption(api, build, env);
  const buildLink = resource('builds', build.id);
  if (!target) {
    target = (await api('POST', 'appStoreVersions', {
      type: 'appStoreVersions', attributes: { platform, versionString: version, releaseType: 'AFTER_APPROVAL' },
      relationships: { app: appLink, build: buildLink },
    })).data;
  } else if (target.attributes.appVersionState === 'PREPARE_FOR_SUBMISSION') {
    const update = { type: 'appStoreVersions', id: target.id, attributes: { versionString: version },
      relationships: { build: buildLink } };
    if (target.attributes.releaseType !== 'SCHEDULED') update.attributes.releaseType = 'AFTER_APPROVAL';
    await api('PATCH', 'appStoreVersions/' + target.id, update);
  } else {
    check(target.relationships.build.data?.id === build.id, 'The review draft has no matching build');
  }
  if (released && target.attributes.appVersionState !== 'READY_FOR_REVIEW') {
    await setNotes(api, target, notesFor(platform, version, released.attributes.versionString) || env.APPLE_WHATS_NEW);
  }
  await setReviewDetail(api, platform, target, released);
  return submit(api, platform, target, build, progress);
}

// The App Store skips the releases its review held back, so What's New covers everything since
// the version it shows now. Without the history (a shallow checkout), use the release's own notes.
function storeNotes(platform, version, live) {
  try {
    return notesSince(platform === 'IOS' ? 'ios' : 'macos', 'v' + version, 'v' + live, 'HEAD');
  } catch {
    return '';
  }
}

const retries = 4;

export async function runReview({ api, platform, version, mode, env, deliver = upload, pause = sleep, now = Date.now, notesFor = storeNotes }) {
  check(Object.hasOwn(platforms, platform) && ['upload', 'release', 'retry'].includes(mode), 'Invalid Apple platform or mode');
  check(mode === 'upload' || ['true', 'false'].includes(env.APPLE_USES_NON_EXEMPT_ENCRYPTION),
    'Set APPLE_USES_NON_EXEMPT_ENCRYPTION to the team’s approved true or false answer');
  const build = buildNumber(version);
  const os = platforms[platform];
  // Everything that must survive a retry, so no pass uploads or submits twice.
  const progress = {};
  let current, start, delivered = false;
  const refresh = async () => {
    const next = await findBuild(api, os, version, build);
    check(!current || current.state === 'ABSENT' || next.state !== 'ABSENT', 'Apple stopped reporting the matching build and delivery');
    current = next;
  };
  const pass = async () => {
    await verifyListing(api);
    await refresh();
    if (current.state === 'ABSENT' && !delivered) {
      check(mode !== 'retry', 'No matching Apple delivery for retry');
      await deliver(platform, version, build);
      delivered = true;
      await refresh();
    }
    start ??= now();
    for (;;) {
      console.log(os, version, 'build', build, 'Apple state', current.state);
      if (current.record) {
        if (mode === 'upload') {
          return { status: 'uploaded', detail: 'Apple processed build ' + build + '. Review is on hold pending store setup.' };
        }
        return review(api, os, version, current.record, env, notesFor, progress);
      }
      if (now() - start >= 600000) {
        check(current.state !== 'ABSENT', 'Apple accepted the upload but no matching delivery record appeared');
        return { status: 'deferred', detail: 'Apple is still processing build ' + build + ' (' + current.state + ')' };
      }
      await pause(20000);
      await refresh();
    }
  };
  // Start over from Apple's current state after an outage. A write that got through is found and kept.
  for (let failures = 1; ; failures++) {
    try {
      return await pass();
    } catch (error) {
      if (!(error instanceof Unavailable) || failures > retries) throw error;
      console.log('::warning::' + error.message + '. Checking Apple again (' + failures + ' of ' + retries + ').');
      await pause(failures * 15000);
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [platform, version, mode] = process.argv.slice(2);
  try {
    const env = process.env;
    const { status, detail } = await runReview({ api: connect(env), platform, version, mode, env });
    const message = [platform, version, status, '—', detail].join(' ');
    console.log((status === 'deferred' ? '::warning::' : '') + message);
    if (env.GITHUB_OUTPUT) appendFileSync(env.GITHUB_OUTPUT, 'status=' + status + '\n');
    if (env.GITHUB_STEP_SUMMARY) appendFileSync(env.GITHUB_STEP_SUMMARY, message + '\n');
  } catch (error) {
    console.error('Apple review failed:', error.message);
    process.exitCode = 1;
  }
}
