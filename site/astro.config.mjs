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
      logo: { src: '../docs/logo.svg' },
      favicon: '/favicon.svg',
      social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/odonckers/botd' }],
      editLink: { baseUrl: 'https://github.com/odonckers/botd/edit/main/docs/' },
      lastUpdated: false,
      customCss: ['./src/styles/site.css'],
      expressiveCode: { themes: [monoDark, monoLight], useStarlightUiThemeColors: true },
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
        {
          label: 'Memory',
          items: [{ label: 'Overview', slug: 'memory' }, 'memory/protocol', 'memory/botmemd'],
        },
      ],
    }),
  ],
});
