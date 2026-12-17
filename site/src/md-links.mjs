// Pages link to each other by file, as `./install.md` or
// `../configuration.md#bot-files`, so the links also work on GitHub. This
// turns each such link into the page's URL on the site.
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const docs = fileURLToPath(new URL('../../docs/', import.meta.url));

export const mdLinks = {
  name: 'botd-md-links',
  link(node, ctx) {
    const m = /^(\.{1,2}\/[^#?]*?)\.md(#.*)?$/.exec(node.url);
    if (!m || !ctx.fileURL) return;
    const dir = path.dirname(fileURLToPath(ctx.fileURL));
    const page = path.relative(docs, path.resolve(dir, m[1]));
    const slug = page.replace(/(^|\/)index$/, '');
    ctx.setProperty(node, 'url', '/' + (slug ? slug + '/' : '') + (m[2] ?? ''));
  },
};
