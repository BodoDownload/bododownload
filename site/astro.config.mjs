import { defineConfig, fontProviders } from 'astro/config';
import sitemap from '@astrojs/sitemap';
import { SITE } from './src/consts.ts';

export default defineConfig({
  site: SITE.url,
  trailingSlash: 'always',
  build: { format: 'directory', inlineStylesheets: 'always' },
  // The content security policy only runs scripts from their own files.
  vite: { build: { assetsInlineLimit: 0 } },
  integrations: [sitemap({ filter: (page) => !page.includes('/404') && !page.endsWith('/pair/') })],
  fonts: [{
    provider: fontProviders.local(),
    name: 'Geist',
    cssVariable: '--font-geist',
    fallbacks: ['system-ui', 'sans-serif'],
    options: { variants: [{ weight: '100 900', style: 'normal', src: ['./src/assets/fonts/geist.woff2'] }] },
  }],
});
