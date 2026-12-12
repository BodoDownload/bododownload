import { ENABLED_KEY, probeHost } from './handoff.mjs';

const enabled = document.querySelector('#enabled');
const status = document.querySelector('#status');
const statusText = document.querySelector('#status-text');
const missing = document.querySelector('#missing');
const retry = document.querySelector('#retry');

function setChecked(value) {
  enabled.setAttribute('aria-checked', String(value));
}

chrome.storage.local.get(ENABLED_KEY).then(settings => {
  setChecked(settings[ENABLED_KEY] !== false);
  enabled.disabled = false;
}).catch(() => {
  statusText.textContent = 'Could not load your setting';
});

enabled.addEventListener('click', async () => {
  const next = enabled.getAttribute('aria-checked') !== 'true';
  setChecked(next);
  enabled.disabled = true;
  try {
    await chrome.storage.local.set({ [ENABLED_KEY]: next });
  } catch {
    setChecked(!next);
    statusText.textContent = 'Could not save your setting';
  } finally {
    enabled.disabled = false;
  }
});

async function check() {
  status.dataset.state = 'checking';
  statusText.textContent = 'Checking…';
  retry.disabled = true;
  const ready = await probeHost(chrome);
  status.dataset.state = ready ? 'ready' : 'missing';
  statusText.textContent = ready ? 'Connected to the app' : 'App not found';
  missing.hidden = ready;
  retry.disabled = false;
}

retry.addEventListener('click', check);
void check();
// Opening the popup answers the "!" a failed right-click handoff leaves on the button.
chrome.tabs.query({ active: true, currentWindow: true })
  .then(([tab]) => chrome.action.setBadgeText({ text: '', tabId: tab?.id }))
  .catch(() => {});
