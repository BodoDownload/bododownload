import { ENABLED_KEY, probeHost } from './handoff.mjs';

const enabled = document.querySelector('#enabled');
const check = document.querySelector('#check');
const status = document.querySelector('#status');

chrome.storage.local.get(ENABLED_KEY).then(settings => {
  enabled.checked = settings[ENABLED_KEY] === true;
  enabled.disabled = false;
}).catch(() => {
  status.textContent = 'Could not load the download preference.';
});

enabled.addEventListener('change', async () => {
  const nextValue = enabled.checked;
  enabled.disabled = true;
  try {
    await chrome.storage.local.set({ [ENABLED_KEY]: nextValue });
  } catch {
    enabled.checked = !nextValue;
    status.textContent = 'Could not save the download preference.';
  } finally {
    enabled.disabled = false;
  }
});

check.addEventListener('click', async () => {
  check.disabled = true;
  status.textContent = 'Checking connection…';
  status.textContent = await probeHost(chrome)
    ? 'The BodoDownload browser connector is ready.'
    : 'Install the BodoDownload browser connector, then try again.';
  check.disabled = false;
});
