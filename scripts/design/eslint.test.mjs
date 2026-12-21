import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ESLint } from 'eslint';

// The TS project service requires real project paths. lintText only checks
// these in-memory snippets, without writing anything to those paths.
const eslint = new ESLint();
async function rules(filePath, source) {
  const [result] = await eslint.lintText(source, { filePath });
  assert.equal(result.fatalErrorCount, 0, result.messages[0]?.message);
  return result.messages.map(message => message.ruleId).sort();
}

test('typed code must handle promises, including callbacks passed to timers', async () => {
  assert.deepEqual(await rules('src/main.ts', `
    Promise.resolve();
    setInterval(async () => { await Promise.resolve(); }, 20);
  `), ['@typescript-eslint/no-floating-promises', '@typescript-eslint/no-misused-promises']);
});

test('feature components use the shared controls and icons', async () => {
  const path = 'src/features/downloads/Details.svelte';
  const errors = await rules(path, `
    <script lang="ts">
      import Icon from '@tabler/icons-svelte-runes/icons/adjustments';
      import { Switch } from 'bits-ui';
      import Modal from '$lib/ui/Modal.svelte';
      Promise.resolve();
    </script>
    <Icon /><Switch /><Modal />
    <dialog></dialog><select></select><input type="checkbox"><input type="radio">
    <button>Start</button>
  `);
  assert.deepEqual(errors, [
    '@typescript-eslint/no-floating-promises',
    'no-restricted-imports', 'no-restricted-imports', 'no-restricted-imports',
    'no-restricted-syntax', 'no-restricted-syntax',
    'svelte/button-has-type',
    'svelte/no-restricted-html-elements', 'svelte/no-restricted-html-elements',
  ]);
  assert.deepEqual(await rules(path, `
    <script lang="ts">import { Button } from '$lib/ui';</script>
    <Button>Start</Button>
  `), []);
});

test('extension workers, popups and Node scripts have different globals', async () => {
  assert.deepEqual(await rules('browser/chrome/worker.js', 'chrome.runtime.sendMessage(document.title);'), ['no-undef']);
  assert.deepEqual(await rules('browser/chrome/popup.js', 'chrome.runtime.sendMessage(document.title, process.cwd());'), ['no-undef']);
  assert.deepEqual(await rules('scripts/design/lint.mjs', 'console.log(process.cwd(), document.title);'), ['no-undef']);
});
