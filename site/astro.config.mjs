// The botd docs site. It renders the Markdown in ../docs, so the pages
// read the same on GitHub and at botd.sh.
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { satteri } from '@astrojs/markdown-satteri';
import { mdLinks } from './src/md-links.mjs';
import { monoDark, monoLight } from './src/mono-themes.mjs';

export default defineConfig({
  site: 'https://botd.sh',
  markdown: { processor: satteri({ mdastPlugins: [mdLinks] }) },
  integrations: [
    starlight({
      title: 'botd',
      description: 'A backing daemon for bots that anyone can attach to, defined by open protocols.',
      logo: { dark: '../docs/brand/lockup-dark.svg', light: '../docs/brand/lockup-light.svg', alt: 'botd', replacesTitle: true },
      favicon: '/favicon.svg',
      head: [
        { tag: 'meta', attrs: { property: 'og:image', content: 'https://botd.sh/social-card.png' } },
        { tag: 'meta', attrs: { name: 'twitter:card', content: 'summary_large_image' } },
      ],
      social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/odonckers/botd' }],
      editLink: { baseUrl: 'https://github.com/odonckers/botd/edit/main/docs/' },
      lastUpdated: false,
      customCss: [
        '@fontsource/ibm-plex-sans/400.css',
        '@fontsource/ibm-plex-sans/400-italic.css',
        '@fontsource/ibm-plex-sans/600.css',
        '@fontsource/ibm-plex-mono/400.css',
        '@fontsource/ibm-plex-mono/600.css',
        './src/styles/site.css',
      ],
      expressiveCode: {
        themes: [monoDark, monoLight],
        useStarlightUiThemeColors: true,
        // A plain block, never a drawn window with three dots.
        defaultProps: { frame: 'code' },
        styleOverrides: { borderRadius: '0' },
      },
      sidebar: [
        'about',
        'install',
        'setup',
        'configuration',
        'tools',
        {
          label: 'Wire protocol',
          items: [{ label: 'Overview', slug: 'protocol' }, 'protocol/framing', 'protocol/frames'],
        },
        'brand',
      ],
    }),
  ],
});
