// Run only against the extracted development artifact. The native installer,
// Chrome Web Store and normal ZIP all keep the original popup.
import { constants, copyFileSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export function prepare(directory, build) {
  if (!/^[1-9]\d*$/.test(build) || !Number.isSafeInteger(Number(build))) {
    throw new Error('Expected a positive development build number');
  }
  const dir = realpathSync(directory);
  const popup = join(dir, 'popup.html');
  const manifest = JSON.parse(readFileSync(join(dir, 'manifest.json'), 'utf8'));
  if (dir === realpathSync(new URL('../browser/chrome', import.meta.url)) ||
      realpathSync(popup) !== popup || !manifest.key || manifest.action?.default_popup !== 'popup.html') {
    throw new Error('Expected an unpacked tester copy');
  }
  const html = readFileSync(popup, 'utf8');
  if (html.split('</main>').length !== 2 || html.includes('dev-update')) {
    throw new Error('Unexpected extension popup');
  }
  const card = `
      <section class="card" id="dev-update" data-build="${build}" hidden>
        <div class="row">
          <div class="text">
            <span></span>
            <small>Unzip the browser extension into the same folder, then reload it in Extensions.</small>
          </div>
        </div>
        <div class="actions">
          <a class="button primary" target="_blank" rel="noopener noreferrer">View build on GitHub</a>
        </div>
      </section>
      <script type="module" src="dev-update.mjs"></script>
    </main>`;
  copyFileSync(new URL('./dev-extension-popup.mjs', import.meta.url),
    join(dir, 'dev-update.mjs'), constants.COPYFILE_EXCL);
  writeFileSync(popup, html.replace('</main>', card));
}

if (import.meta.main) prepare(process.argv[2], process.argv[3]);
