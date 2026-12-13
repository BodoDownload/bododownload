// Fails the build when a page loses an SEO basic: one h1, a title and description of
// sensible length, an absolute canonical that matches the sitemap, parseable JSON-LD,
// alt text on every image, and a link-preview image of the right size.
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';

const dist = process.argv[2] ?? 'dist';
const origin = 'https://bododownload.com';
const problems = [];

const pages = [];
(function walk(dir) {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) walk(path);
    else if (name.endsWith('.html')) pages.push(path);
  }
})(dist);

const sitemap = readFileSync(join(dist, 'sitemap-0.xml'), 'utf8');
const listed = [...sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)].map((m) => m[1]);

for (const file of pages) {
  const html = readFileSync(file, 'utf8');
  const page = relative(dist, file);
  const is404 = page === '404.html';
  const fail = (what) => problems.push(`${page}: ${what}`);

  const h1s = html.match(/<h1[\s>]/g)?.length ?? 0;
  if (h1s !== 1) fail(`${h1s} h1 elements, expected 1`);

  const title = html.match(/<title>([^<]*)<\/title>/)?.[1] ?? '';
  if (title.length < 15 || title.length > 60) fail(`title is ${title.length} characters: "${title}"`);

  const description = html.match(/<meta name="description" content="([^"]*)"/)?.[1] ?? '';
  if (!is404 && (description.length < 70 || description.length > 160)) fail(`description is ${description.length} characters`);

  const canonical = html.match(/<link rel="canonical" href="([^"]*)"/)?.[1];
  if (is404) {
    if (canonical) fail('the 404 page has a canonical link');
    if (!html.includes('noindex')) fail('the 404 page is indexable');
  } else {
    if (!canonical?.startsWith(`${origin}/`) || !canonical.endsWith('/')) fail(`canonical "${canonical}" is not an absolute URL with a trailing slash`);
    else if (!listed.includes(canonical)) fail(`canonical ${canonical} is missing from the sitemap`);
  }

  for (const [, json] of html.matchAll(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/g)) {
    try { JSON.parse(json); } catch (error) { fail(`JSON-LD does not parse: ${error.message}`); }
  }

  for (const [img] of html.matchAll(/<img\b[^>]*>/g)) if (!/\balt="[^"]+"/.test(img)) fail(`image without alt text: ${img.slice(0, 80)}`);

  for (const tag of ['og:title', 'og:description', 'og:image', 'twitter:card']) if (!html.includes(`"${tag}"`)) fail(`missing ${tag}`);
}

const og = readFileSync(join(dist, 'og.png'));
const [width, height] = [og.readUInt32BE(16), og.readUInt32BE(20)];
if (width !== 1200 || height !== 630) problems.push(`og.png is ${width}×${height}, expected 1200×630`);
if (og.length > 300_000) problems.push(`og.png is ${og.length} bytes; keep it under 300 KB`);
if (!readFileSync(join(dist, 'robots.txt'), 'utf8').includes(`${origin}/sitemap-index.xml`)) problems.push('robots.txt does not point to the sitemap');

if (problems.length) {
  console.error(problems.map((p) => `✗ ${p}`).join('\n'));
  process.exit(1);
}
console.log(`✓ ${pages.length} pages, ${listed.length} in the sitemap, link preview ${width}×${height} (${Math.round(og.length / 1024)} KB)`);
