// Fails when a page in dist/ links to a page or anchor the site does not have.
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const dist = new URL('../dist/', import.meta.url).pathname;
const pages = new Map();
for (const file of readdirSync(dist, { recursive: true })) {
  if (!file.endsWith('.html')) continue;
  const html = readFileSync(join(dist, file), 'utf8');
  const url = '/' + file.replace(/(^|\/)index\.html$/, '$1');
  pages.set(url, { html, ids: new Set([...html.matchAll(/id="([^"]+)"/g)].map((m) => m[1])) });
}

const skip = /^(https?:|mailto:|\/_astro\/|\/pagefind\/|\/favicon|\/sitemap)/;
let broken = 0;
for (const [url, { html }] of pages) {
  for (const [, href] of html.matchAll(/href="([^"]+)"/g)) {
    if (skip.test(href)) continue;
    const [path, hash] = href.split('#');
    const target = pages.get(path || url);
    if (!target || (hash && hash !== '_top' && !target.ids.has(hash))) {
      console.error(`${url}: broken link ${href}`);
      broken++;
    }
  }
}
console.log(`${pages.size} pages, ${broken} broken links`);
process.exit(broken ? 1 : 0);
