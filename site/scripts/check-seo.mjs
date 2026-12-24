// Fails the build when a page loses an SEO basic: one h1, a title and description of
// sensible length, an absolute canonical that matches the sitemap, parseable JSON-LD,
// alt text on every image, and a link-preview image of the right size.
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative, sep } from 'node:path';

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

const titles = new Set();
const descriptions = new Set();
const canonicalPages = new Map();
const internalLinks = new Set();

for (const file of pages) {
  const html = readFileSync(file, 'utf8');
  const page = relative(dist, file).split(sep).join('/');
  const unlisted = page === '404.html' || page === 'pair/index.html';
  const fail = (what) => problems.push(`${page}: ${what}`);

  const h1s = html.match(/<h1[\s>]/g)?.length ?? 0;
  if (h1s !== 1) fail(`${h1s} h1 elements, expected 1`);

  // Astro can remove a line break that was the only space next to an inline link.
  for (const match of html.matchAll(/[\p{L}\p{N}]<a\s|<\/a>[\p{L}\p{N}]/gu)) {
    const nearby = html.slice(Math.max(0, match.index - 24), match.index + 28);
    fail(`missing space next to a link near "${nearby}"`);
  }

  const title = html.match(/<title>([^<]*)<\/title>/)?.[1] ?? '';
  if (title.length < 15 || title.length > 60) fail(`title is ${title.length} characters: "${title}"`);

  const description = html.match(/<meta name="description" content="([^"]*)"/)?.[1] ?? '';
  if (!unlisted && (description.length < 70 || description.length > 160)) fail(`description is ${description.length} characters`);

  const canonical = html.match(/<link rel="canonical" href="([^"]*)"/)?.[1];
  if (unlisted) {
    if (canonical) fail('an unlisted page has a canonical link');
    if (!html.includes('noindex')) fail('an unlisted page is indexable');
  } else {
    if (!canonical?.startsWith(`${origin}/`) || !canonical.endsWith('/')) fail(`canonical "${canonical}" is not an absolute URL with a trailing slash`);
    else if (!listed.includes(canonical)) fail(`canonical ${canonical} is missing from the sitemap`);
  }

  if (!unlisted) {
    const expected = origin + '/' + page.replace(/index\.html$/, '');
    if (canonical !== expected) fail(`expected canonical ${expected}, got ${canonical}`);
    if (!html.includes(`property="og:url" content="${expected}"`)) fail('link preview URL differs from the canonical');
    if (/<meta name="robots"[^>]*noindex/i.test(html)) fail('noindex on a public page');
    if (titles.has(title)) fail('duplicate page title');
    if (descriptions.has(description)) fail('duplicate meta description');
    titles.add(title);
    descriptions.add(description);
    canonicalPages.set(expected, html);
    for (const [, href] of html.matchAll(/<a\s[^>]*?href="([^"]+)"/g)) {
      const link = new URL(href, expected);
      if (link.origin === origin) internalLinks.add(link.href);
    }
  }

  if (!html.includes('type="application/ld+json"')) fail('missing structured data');
  for (const [, json] of html.matchAll(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/g)) {
    try { JSON.parse(json); } catch (error) { fail(`JSON-LD does not parse: ${error.message}`); }
  }

  for (const [img] of html.matchAll(/<img\b[^>]*>/g)) if (!/\balt="[^"]+"/.test(img)) fail(`image without alt text: ${img.slice(0, 80)}`);

  for (const tag of ['og:title', 'og:description', 'og:image', 'twitter:card']) if (!html.includes(`"${tag}"`)) fail(`missing ${tag}`);
}

if (new Set(listed).size !== listed.length) problems.push('duplicate URL in sitemap');
for (const url of listed) if (!canonicalPages.has(url)) problems.push(`no public page for ${url}`);
for (const href of internalLinks) {
  const { pathname, hash } = new URL(href);
  if (pathname.endsWith('.csv')) {
    const file = statSync(join(dist, pathname), { throwIfNoEntry: false });
    if (!file?.isFile() || !file.size) problems.push(`missing or empty CSV: ${href}`);
    continue;
  }
  const target = canonicalPages.get(origin + pathname);
  if (!target) problems.push(`internal page missing or noncanonical: ${href}`);
  else if (hash && !target.includes(`id="${hash.slice(1)}"`)) problems.push(`missing anchor: ${href}`);
}

const og = readFileSync(join(dist, 'og.png'));
const [width, height] = [og.readUInt32BE(16), og.readUInt32BE(20)];
if (width !== 1200 || height !== 630) problems.push(`og.png is ${width}×${height}, expected 1200×630`);
if (og.length > 300_000) problems.push(`og.png is ${og.length} bytes; keep it under 300 KB`);
const robots = readFileSync(join(dist, 'robots.txt'), 'utf8');
if (!robots.includes(`${origin}/sitemap-index.xml`)) problems.push('robots.txt does not point to the sitemap');
// Cloudflare turns every email link into a /cdn-cgi/ address that search engines report as a 404.
if (!/^Disallow: \/cdn-cgi\/$/m.test(robots)) problems.push('robots.txt lets search engines crawl /cdn-cgi/');

// Cloudflare Pages reads these from the build. Blocks start at the margin, their headers don't.
const headers = new Map(readFileSync(join(dist, '_headers'), 'utf8').split(/\n(?=\S)/)
  .map((block) => [block.split('\n', 1)[0], block]));
if (!/Strict-Transport-Security: max-age=\d{8,}/.test(headers.get('/*') ?? '')) problems.push('_headers does not force HTTPS');
for (const path of ['/*.csv', 'https://bododownload.pages.dev/*', 'https://bododownload-6l8.pages.dev/*']) {
  if (!headers.get(path)?.includes('X-Robots-Tag: noindex')) problems.push(`_headers lets search engines index ${path}`);
}

// The content security policy blocks inline scripts, so the pairing page needs its own file.
const pair = readFileSync(join(dist, 'pair/index.html'), 'utf8');
if (/<script(?![^>]*(?:\bsrc=|application\/ld\+json))/.test(pair)) problems.push('pair/index.html: an inline script the content security policy blocks');
// Phones open the pairing link in the app only while these files match its signing.
const known = (name) => JSON.parse(readFileSync(join(dist, '.well-known', name), 'utf8'));
if (known('assetlinks.json')[0].target.package_name !== 'com.bododownload.client') problems.push('assetlinks.json names another app');
if (!known('apple-app-site-association').applinks.details[0].appIDs.includes('J4S8Q93R7C.com.bododownload.client')) problems.push('apple-app-site-association names another app');
if (!headers.get('/.well-known/apple-app-site-association')?.includes('Content-Type: application/json')) problems.push('_headers does not serve apple-app-site-association as JSON');

if (problems.length) {
  console.error(problems.map((p) => `✗ ${p}`).join('\n'));
  process.exit(1);
}
console.log(`✓ ${pages.length} pages, ${listed.length} in the sitemap, link preview ${width}×${height} (${Math.round(og.length / 1024)} KB)`);
