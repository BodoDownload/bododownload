import { defineConfig } from 'eslint/config';
import js from '@eslint/js';
import svelte from 'eslint-plugin-svelte';
import globals from 'globals';
import ts from 'typescript-eslint';
import { layers } from './scripts/architecture/web.mjs';

const popup = ['browser/chrome/popup.js', 'scripts/dev-extension-popup.mjs'];

export default defineConfig(
  {
    linterOptions: { reportUnusedDisableDirectives: 'error', reportUnusedInlineConfigs: 'error' },
    extends: [js.configs.recommended],
    rules: {
      eqeqeq: ['error', 'always', { null: 'ignore' }],
      'no-eval': 'error',
      'no-implied-eval': 'error',
      'no-new-func': 'error',
      'no-throw-literal': 'error',
      'no-var': 'error',
      'no-promise-executor-return': 'error',
    },
  },
  {
    // A Svelte component has separate module and instance scripts. Its runes
    // can require let even when there is no assignment in the script.
    files: ['**/*.{js,mjs,ts}'],
    rules: {
      'prefer-const': 'error',
      'no-duplicate-imports': ['error', { allowSeparateTypeImports: true }],
    },
  },
  {
    // The installer artwork script also executes a callback in Playwright.
    files: ['scripts/design/installer.mjs'],
    languageOptions: { globals: { Image: 'readonly', document: 'readonly', FontFace: 'readonly' } },
  },
  {
    files: ['eslint.config.mjs', 'scripts/**/*.mjs', 'browser/**/test/**/*.mjs', 'src/features/**/*.test.mjs', 'crates/slint-app/examples/*.mjs', 'vite.config.ts'],
    ignores: popup,
    languageOptions: { globals: globals.nodeBuiltin },
  },
  {
    files: popup,
    languageOptions: { globals: { ...globals.browser, chrome: 'readonly' } },
  },
  {
    files: ['browser/chrome/worker.js', 'browser/chrome/*.mjs'],
    languageOptions: { globals: { ...globals.serviceworker, chrome: 'readonly' } },
  },
  {
    files: ['src/**/*.{ts,svelte}', 'vite.config.ts'],
    extends: [ts.configs.recommended],
    languageOptions: {
      parserOptions: {
        projectService: true,
        tsconfigRootDir: import.meta.dirname,
        extraFileExtensions: ['.svelte'],
      },
    },
  },
  {
    files: ['src/**/*.ts', 'vite.config.ts'],
    extends: [ts.configs.recommendedTypeChecked],
    rules: {
      '@typescript-eslint/no-misused-spread': 'error',
      '@typescript-eslint/no-unnecessary-type-arguments': 'error',
      '@typescript-eslint/switch-exhaustiveness-check': 'error',
    },
  },
  {
    files: ['src/**/*.{ts,svelte}'],
    plugins: { bodo: { rules: { layers } } },
    rules: { 'bodo/layers': 'error' },
    languageOptions: { globals: globals.browser },
  },
  {
    files: ['src/{app,features}/**/*.{svelte,ts}'],
    rules: {
      'no-restricted-imports': ['error', {
        paths: [{ name: 'bits-ui', allowImportNames: ['Dialog'], message: 'Use the controls in $lib/ui.' }],
        patterns: [
          { group: ['@tabler/*'], message: 'Use the shared icons from $lib/icons.' },
          { group: ['**/ui/*.svelte'], message: 'Import shared controls from $lib/ui.' },
          { group: ['**/design/tokens.json', '**/design/tokens.css'], message: 'Use $lib/design and the shared Flow styles.' },
        ],
      }],
    },
  },
  {
    files: ['src/**/*.svelte', 'src/**/*.svelte.ts'],
    extends: [svelte.configs.recommended],
    languageOptions: { parserOptions: { parser: ts.parser } },
    rules: {
      // Check async code without inferring generated component props as any.
      '@typescript-eslint/no-floating-promises': 'error',
      '@typescript-eslint/no-misused-promises': 'error',
      '@typescript-eslint/await-thenable': 'error',
      '@typescript-eslint/no-unused-vars': ['error', { argsIgnorePattern: '^_$' }],
      'svelte/button-has-type': 'error',
      'svelte/no-at-html-tags': 'error',
      // Local Map/Set copies and temporary drafts are intentionally non-reactive.
      'svelte/prefer-svelte-reactivity': 'off',
      'svelte/prefer-writable-derived': 'off',
    },
  },
  {
    files: ['src/{app,features}/**/*.svelte'],
    rules: {
      'svelte/no-restricted-html-elements': ['error', {
        elements: ['select', 'dialog'],
        message: 'Use Segmented, Menu or Modal from $lib/ui.',
      }],
      'no-restricted-syntax': ['error', {
        selector: 'SvelteElement[kind="html"][name.name="input"] > SvelteStartTag > SvelteAttribute[key.name="type"] > SvelteLiteral[value=/^(checkbox|radio)$/i]',
        message: 'Use Checkbox, Switch or Segmented from $lib/ui.',
      }],
    },
  },
);
