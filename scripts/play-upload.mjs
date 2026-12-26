// Submit the release workflow's signed AAB to Google Play. Keep credentials in memory.
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';
import { notesSince } from './whats-new.mjs';

const api = 'https://androidpublisher.googleapis.com';
export const app = '/androidpublisher/v3/applications/com.bododownload.client';
export const edits = app + '/edits';
export const json = { 'Content-Type': 'application/json' };

export class Deferred extends Error {}
class ReleaseListDenied extends Error {}

// Only print known diagnostics. Google errors can echo credentials or other request fields.
async function request(url, method, headers, body) {
  const response = await fetch(url, {
    method, headers, body, redirect: 'error', signal: AbortSignal.timeout(120_000),
  }).catch(() => {
    throw new Error('Could not reach ' + url + '. Check connectivity and retry with the same signed AAB.');
  });
  if (method === 'DELETE' && response.ok) return;
  const bodyText = await response.text();
  // A track that has never had a release can return an empty success instead
  // of {}. Only accept that for the release list. A commit still needs proof.
  if (response.ok && method === 'GET' && url.endsWith('/releases') &&
      ['', 'null'].includes(bodyText.trim())) return { releases: [] };
  let data;
  try {
    data = JSON.parse(bodyText);
  } catch {
    if (response.ok) throw new Error('Invalid JSON from ' + url + ' (HTTP ' + response.status + ').');
  }
  if (!response.ok) {
    const message = data?.error?.message || '';
    if (data?.error?.details?.some(d => d.reason === 'CHANGES_ALREADY_IN_REVIEW')
      || /already have changes in review/i.test(message)) {
      throw new Deferred('Google Play started another review. Submission deferred.');
    }
    let hint = 'Check Play Console for release requirements and pending changes.';
    if (response.status === 401) {
      hint = 'Check PLAY_ACCESS_TOKEN and the runner clock.';
    } else if (response.status === 403) {
      hint = 'Check the Google Play Developer API and service account access to this track for BodoDownload.';
    } else if (response.status === 404) {
      hint = 'Check the app package, Play Console setup and service account access. See docs/google-play.md.';
    } else if (/changesNotSentForReview/.test(message)) {
      hint = 'Google requires manual review submission. Resolve the rejection and submit the AAB in Play Console.';
    } else if (/draft app/i.test(message)) {
      hint = 'Finish initial publication in Play Console before enabling production submissions.';
    } else if (/signed|signature|certificate/i.test(message)) {
      hint = 'Verify the AAB was signed with the upload key registered in Play Console.';
    } else if (/version code.*used/i.test(message)) {
      hint = 'Play already has this version code. Check the signed artifact and release tag.';
    } else if (response.status === 409 || response.status === 429 || response.status >= 500) {
      hint = 'Retry this job with the same signed AAB.';
    }
    const detail = method + ' ' + url + ' returned HTTP ' + response.status + '. ' + hint;
    if (response.status === 403 && method === 'GET' && url.endsWith('/releases')) {
      throw new ReleaseListDenied(detail);
    }
    throw Object.assign(new Error(detail), { status: response.status });
  }
  if (!data || typeof data !== 'object' || Array.isArray(data)) throw new Error('Invalid response from ' + url);
  return data;
}

export function publisher(access_token) {
  if (typeof access_token !== 'string' || !/^[!-~]+$/.test(access_token)) {
    throw new Error('Google did not issue a Play access token.');
  }
  return (method, path, body, headers) =>
    request(api + path, method, { Authorization: 'Bearer ' + access_token, ...headers }, body);
}

// Track status "completed" requests full rollout. Only releases.list reports review state.
async function listReleases(play, track, allowUnavailable = false) {
  const path = app + '/tracks/' + encodeURIComponent(track) + '/releases';
  const response = await play('GET', path).catch(error => {
    if (allowUnavailable && error instanceof ReleaseListDenied) return null;
    throw error;
  });
  if (response === null) return null;
  const { releases = [] } = response;
  if (!Array.isArray(releases) || releases.some(r => r.track !== track || !r.releaseLifecycleState)) {
    throw new Error('Unexpected response listing Play releases.');
  }
  return releases;
}

// Play only lists tracks (including custom testing tracks) inside an edit.
// The release queue serializes this bot's edits. Never commit a status lookup.
export async function playReviews(play) {
  const { id } = await play('POST', edits, '{}', json);
  if (!id || typeof id !== 'string') throw new Error('Missing Google Play edit');
  const edit = edits + '/' + encodeURIComponent(id);
  try {
    const { tracks } = await play('GET', edit + '/tracks');
    if (!Array.isArray(tracks) || !tracks.some(t => t.track === 'production') ||
        !tracks.some(t => ['qa', 'internal'].includes(t.track)) ||
        new Set(tracks.map(t => t.track)).size !== tracks.length) throw new Error('Incomplete Play track list');
    const results = [];
    for (const { track, releases = [] } of tracks) {
      if (!track || !Array.isArray(releases)) throw new Error('Unexpected Play track');
      const current = await listReleases(play, track);
      if (!current.length && !releases.length) continue;
      const states = current.map(r => r.releaseLifecycleState.replace(/^RELEASE_LIFECYCLE_STATE_/, ''));
      const complete = states.length > 0 && releases.every(r => r.status === 'completed');
      const clear = complete && states.every(s => s === 'PUBLISHED');
      const waiting = complete && !clear && states.every(s => ['PUBLISHED', 'IN_REVIEW'].includes(s));
      results.push({ store: 'Play ' + track, clear, waiting, state: states.join(', ') || 'missing release status' });
    }
    if (!results.length) throw new Error('Play returned no release history');
    return results;
  } finally {
    await play('DELETE', edit);
  }
}

// Internal testing can be verified independently of the review API. Read only
// the committed track from a fresh edit, never the response to our own PUT.
function internalCode(tracks, track) {
  const matching = tracks?.filter(t => t.track === track);
  if (matching?.length !== 1) throw new Error('Cannot identify the internal testing track.');
  const { releases = [] } = matching[0];
  if (Array.isArray(releases) && !releases.length) return 0;
  const [active] = releases;
  if (releases.length !== 1 || active.status !== 'completed' || !Array.isArray(active.versionCodes)
      || active.versionCodes.length !== 1 || !/^[1-9]\d{0,9}$/.test(active.versionCodes[0])) {
    throw new Error('Expected one completed internal release. Check for draft or staged builds.');
  }
  return Number(active.versionCodes[0]);
}

async function verifyInternalCommit(play, track, code, sha256) {
  const { id } = await play('POST', edits, '{}', json);
  if (!id) throw new Error('Could not verify the committed internal track.');
  const edit = edits + '/' + encodeURIComponent(id);
  try {
    const { tracks } = await play('GET', edit + '/tracks');
    const { bundles = [] } = await play('GET', edit + '/bundles');
    if (internalCode(tracks, track) !== code || !bundles.some(b => b.versionCode === code && b.sha256 === sha256)) {
      throw new Error('Internal track or SHA-256 does not match the committed build. Check Play Console.');
    }
  } finally {
    await play('DELETE', edit);
  }
}

function reviewState(releases, track, code) {
  if (releases.some(r => r.activeArtifacts?.some(a => a.versionCode > code))) {
    throw new Error('A newer build already exists on ' + track + '. Refusing to supersede it.');
  }
  const release = releases.find(r => r.track === track && r.activeArtifacts?.some(a => a.versionCode === code));
  if (!release) return;
  switch (release.releaseLifecycleState) {
    case 'RELEASE_LIFECYCLE_STATE_IN_REVIEW': return 'IN_REVIEW';
    case 'RELEASE_LIFECYCLE_STATE_APPROVED_NOT_PUBLISHED': return 'APPROVED_NOT_PUBLISHED';
    case 'RELEASE_LIFECYCLE_STATE_PUBLISHED': return 'PUBLISHED';
    case 'RELEASE_LIFECYCLE_STATE_NOT_SENT_FOR_REVIEW':
      throw new Error('Play has build ' + code + ' awaiting submission. Open Publishing overview and select Send for review.');
    case 'RELEASE_LIFECYCLE_STATE_NOT_APPROVED':
      throw new Error('Play rejected build ' + code + '. Resolve the rejection in Play Console.');
    case 'RELEASE_LIFECYCLE_STATE_DRAFT':
      throw new Error('Build ' + code + ' is still a draft. Check Play Console.');
    default: throw new Error('Unknown Play review state for build ' + code + '. Check Publishing overview.');
  }
}

// A commit can include changes from other tracks. Check all visible releases before uploading.
async function checkPending(play, edit, track, code, releases, knownTracks) {
  const tracks = knownTracks ?? (await play('GET', edit + '/tracks')).tracks;
  if (!tracks?.some(t => t.track === track)) throw new Error('Cannot find ' + track + ' in Play Console.');
  for (const entry of tracks) {
    // Only internal delivery has knownTracks. An occupied unrelated track always requires review data.
    const current = entry.track === track ? releases
      : await listReleases(play, entry.track, !!knownTracks && !entry.releases?.length);
    for (const release of current ?? []) {
      switch (release.releaseLifecycleState) {
        case 'RELEASE_LIFECYCLE_STATE_PUBLISHED': break;
        case 'RELEASE_LIFECYCLE_STATE_IN_REVIEW':
        case 'RELEASE_LIFECYCLE_STATE_APPROVED_NOT_PUBLISHED':
          throw new Deferred('Another Google Play release is in review or awaiting publication. Submission deferred.');
        default:
          throw new Error('Resolve pending or rejected releases in Play Console before submitting a new build.');
      }
    }
    if (entry.releases?.some(r => r.status === 'draft' || (entry.track === track && r.status !== 'completed'))) {
      throw new Error('Resolve draft or staged releases in Play Console before submitting a new build.');
    }
    if (entry.track === track && entry.releases?.some(r => r.versionCodes?.some(v => Number(v) >= code))) {
      throw new Error('Play already has this or a newer build on the track. Check Publishing overview before retrying.');
    }
    if (current?.length === 0 && entry.releases?.length) {
      throw new Error('Play lists releases on ' + entry.track + ' but did not return their review status.');
    }
  }
}

function parseRelease(args) {
  const [file, tag, track] = args;
  if (file === '--max-code' && args.length === 1) return null;
  const validTag = /^v(0|[1-9]\d{0,3})\.(0|[1-9]\d{0,2})\.(0|[1-9]\d{0,2})$/;
  if (args.length !== 3 || !validTag.test(tag) || !['production', 'internal', 'alpha', 'beta'].includes(track)) {
    throw new Error('Run node scripts/play-upload.mjs <file.aab> vX.Y.Z <production|internal|alpha|beta> or --max-code');
  }
  const code = tag.slice(1).split('.').reduce((n, part) => n * 1000 + Number(part), 0);
  if (!code || code > 2100000000) throw new Error('Invalid Android version code for ' + tag);
  const bundle = readFileSync(file);
  if (!bundle.length) throw new Error('Empty Android App Bundle.');
  return { tag, track, code, bundle };
}

// Notes go to the listing's default language. Play caps each language at 500 characters.
export async function upload(args, accessToken, pause = sleep, notes = '') {
  const release = parseRelease(args);
  const play = publisher(accessToken);
  const { id } = await play('POST', edits, '{}', json);
  if (!id) throw new Error('Google Play did not open an edit.');
  const edit = edits + '/' + encodeURIComponent(id);
  let committed = false;
  try {
    const { bundles = [] } = await play('GET', edit + '/bundles');
    if (!release) {
      const { apks = [] } = await play('GET', edit + '/apks');
      return Math.max(0, ...bundles.concat(apks).map(b => b.versionCode));
    }

    const { tag, code, bundle } = release;
    let { track } = release;
    let tracks;
    if (track === 'internal') {
      // Play documents "qa". Use the exact internal track ID returned for this app.
      ({ tracks } = await play('GET', edit + '/tracks'));
      const ids = tracks?.filter(t => t.track === 'internal' || t.track === 'qa');
      if (ids?.length !== 1) throw new Error('Expected one internal testing track in Play Console.');
      track = ids[0].track;
    }
    const label = 'Google Play ' + track + ' ' + tag + ' (build ' + code + ')';
    const sha256 = createHash('sha256').update(bundle).digest('hex');
    const existing = bundles.find(b => b.versionCode === code);
    const internal = release.track === 'internal';
    const delivered = 'active on the internal track (SHA-256 verified, review status unavailable)';
    const current = await listReleases(play, track, internal);
    const state = current === null
      ? (internalCode(tracks, track) === code ? delivered : undefined)
      : reviewState(current, track, code);
    if (!state) await checkPending(play, edit, track, code, current, tracks);
    if (state && !existing) throw new Error('Cannot confirm the SHA-256 of the existing release. Check the AAB in Play Console.');
    const artifact = existing ?? await play('POST', '/upload' + edit + '/bundles?uploadType=media',
      bundle, { 'Content-Type': 'application/octet-stream' });
    if (artifact.versionCode !== code || artifact.sha256 !== sha256) {
      throw new Error('Play version code or SHA-256 differs from ' + tag + '. Retry with the original signed AAB.');
    }
    if (state) return label + ' already ' + state;

    const releases = [{ name: tag, versionCodes: [String(code)], status: 'completed' }];
    // Play skips the releases in between, so the notes cover everything since the track's live one.
    let text = typeof notes === 'string' ? notes.trim() : '';
    if (typeof notes === 'function') {
      const { releases: live = [] } = await play('GET', edit + '/tracks/' + encodeURIComponent(track));
      const shown = live.find(r => r.status === 'completed' && !r.versionCodes?.includes(String(code)))?.name;
      text = (notes(shown) || '').trim();
    }
    if (text) {
      if (text.length > 500) throw new Error('Google Play release notes exceed 500 characters.');
      const { defaultLanguage } = await play('GET', edit + '/details');
      if (!/^[a-z]{2,3}(-[A-Za-z0-9]+)*$/.test(defaultLanguage ?? '')) {
        throw new Error('Google Play returned no default listing language for the release notes.');
      }
      releases[0].releaseNotes = [{ language: defaultLanguage, text }];
    }
    await play('PUT', edit + '/tracks/' + track, JSON.stringify({ track, releases }), json);
    // Also guard against another review starting between preflight and commit.
    await play('POST', edit + ':commit?changesInReviewBehavior=ERROR_IF_IN_REVIEW');
    committed = true;

    // Allow the separate lifecycle endpoint a short propagation delay. Never replay a commit.
    for (const delay of [0, 2000, 5000, 10000]) {
      if (delay) await pause(delay);
      const latest = await listReleases(play, track, internal);
      if (latest === null) {
        await verifyInternalCommit(play, track, code, sha256);
        return label + ' ' + delivered;
      }
      const result = reviewState(latest, track, code);
      if (result) return label + ' ' + result;
    }
    throw new Error(label + ' committed, but review is unconfirmed. Check Publishing overview and retry this job.');
  } finally {
    if (!committed) {
      await play('DELETE', edit).catch(() => console.warn('Could not discard the temporary Play edit.'));
    }
  }
}

if (import.meta.main) {
  try {
    const [, tag] = process.argv.slice(2);
    const fallback = process.env.PLAY_RELEASE_NOTES ?? '';
    const notes = shown => {
      if (!/^v\d+\.\d+\.\d+$/.test(shown ?? '')) return fallback;
      try { return notesSince('play', tag, shown); } catch { return fallback; }
    };
    console.log(await upload(process.argv.slice(2), process.env.PLAY_ACCESS_TOKEN, sleep, notes));
  } catch (error) {
    console.error(error.message);
    process.exitCode = error instanceof Deferred ? 75 : 1;
  }
}
