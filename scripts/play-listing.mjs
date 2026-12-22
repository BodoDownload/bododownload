// Make the Google Play listing match store/play/listing.json and its images.
// An image type that differs in any way is emptied and uploaded again in order,
// since Play can't reorder. A listing that already matches commits nothing.
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { Deferred, edits, json, publisher } from './play-upload.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const listingFile = join(root, 'store/play/listing.json');
const limits = { icon: [1, 1], featureGraphic: [1, 1], phoneScreenshots: [2, 8],
  sevenInchScreenshots: [1, 8], tenInchScreenshots: [1, 8] };

function check(value, message) {
  if (!value) throw new Error(message);
}

// Resolve each image type to its files, in upload order.
export function readListing(file = listingFile) {
  const listing = JSON.parse(readFileSync(file, 'utf8'));
  const base = dirname(file);
  check(listing.title?.length <= 30, 'Play titles take 30 characters');
  check(listing.shortDescription?.length <= 80, 'Play short descriptions take 80 characters');
  check(listing.fullDescription?.length <= 4000, 'Play full descriptions take 4000 characters');
  const images = {};
  for (const [type, source] of Object.entries(listing.images ?? {})) {
    check(limits[type], 'Unknown Play image type ' + type);
    const files = Array.isArray(source)
      ? source.map(name => join(base, name))
      : readdirSync(join(base, source)).filter(name => /^\d\d\.png$/.test(name)).sort().map(name => join(base, source, name));
    const [min, max] = limits[type];
    check(files.length >= min && files.length <= max, `Play takes ${min} to ${max} ${type}, found ${files.length}`);
    images[type] = files.map(path => {
      const bytes = readFileSync(path);
      check(bytes.length <= 8 * 1024 * 1024, path + ' is over Play’s 8 MB');
      check(bytes.subarray(1, 4).toString() === 'PNG', path + ' is not a PNG');
      return { path, bytes, sha256: createHash('sha256').update(bytes).digest('hex') };
    });
  }
  return { ...listing, images };
}

export async function syncListing(accessToken, listing = readListing()) {
  const play = publisher(accessToken);
  const { id } = await play('POST', edits, '{}', json);
  check(id, 'Google Play did not open an edit.');
  const edit = edits + '/' + encodeURIComponent(id);
  const lang = encodeURIComponent(listing.language);
  const changes = [];
  let committed = false;
  try {
    const details = await play('GET', edit + '/details');
    const wantDetails = { defaultLanguage: listing.language, contactEmail: listing.contactEmail, contactWebsite: listing.contactWebsite };
    if (Object.entries(wantDetails).some(([key, value]) => details[key] !== value)) {
      await play('PATCH', edit + '/details', JSON.stringify(wantDetails), json);
      changes.push('contact details');
    }
    // Only 404 means this language has no listing yet. Anything else would rewrite unchanged text.
    const text = await play('GET', edit + '/listings/' + lang).catch(error => {
      if (error.status !== 404) throw error;
      return {};
    });
    const fields = ['title', 'shortDescription', 'fullDescription'];
    if (fields.some(field => text[field] !== listing[field])) {
      const body = { language: listing.language };
      for (const field of fields) body[field] = listing[field];
      await play('PUT', edit + '/listings/' + lang, JSON.stringify(body), json);
      changes.push('listing text');
    }
    for (const [type, files] of Object.entries(listing.images)) {
      const path = edit + '/listings/' + lang + '/' + type;
      const { images = [] } = await play('GET', path);
      if (images.length === files.length && images.every((image, i) => image.sha256 === files[i].sha256)) continue;
      if (images.length) await play('DELETE', path);
      for (const file of files) {
        const { image } = await play('POST', '/upload' + path + '?uploadType=media', file.bytes, { 'Content-Type': 'image/png' });
        check(image?.sha256 === file.sha256, 'Play stored a different image for ' + file.path);
      }
      const { images: stored = [] } = await play('GET', path);
      check(stored.length === files.length && stored.every((image, i) => image.sha256 === files[i].sha256),
        'Play did not keep ' + type + ' in order');
      changes.push(type);
    }
    if (!changes.length) return 'Google Play listing already matches store/play';
    await play('POST', edit + ':commit?changesInReviewBehavior=ERROR_IF_IN_REVIEW');
    committed = true;
    return 'Google Play listing updated: ' + changes.join(', ');
  } finally {
    if (!committed) await play('DELETE', edit).catch(() => console.warn('Could not discard the temporary Play edit.'));
  }
}

if (import.meta.main) {
  try {
    console.log(await syncListing(process.env.PLAY_ACCESS_TOKEN));
  } catch (error) {
    console.error(error.message);
    process.exitCode = error instanceof Deferred ? 75 : 1;
  }
}
