// Code themes in black, white and grays, like an old terminal. Tokens
// differ by shade and style, never by hue.
const theme = (type, shades) => ({
  name: `botd-${type}`,
  type,
  colors: {
    'editor.background': shades.bg,
    'editor.foreground': shades.fg,
  },
  tokenColors: [
    { scope: ['comment', 'punctuation.definition.comment'], settings: { foreground: shades.dim, fontStyle: 'italic' } },
    { scope: ['string', 'constant', 'markup.inline.raw'], settings: { foreground: shades.mid } },
    { scope: ['keyword', 'storage', 'entity.name.tag', 'support.type.property-name', 'entity.name.section'], settings: { foreground: shades.fg, fontStyle: 'bold' } },
    { scope: ['punctuation', 'meta.brace'], settings: { foreground: shades.dim } },
    { scope: ['markup.underline.link'], settings: { fontStyle: 'underline' } },
  ],
});

export const monoDark = theme('dark', { bg: '#0a0a0a', fg: '#f5f5f5', mid: '#bdbdbd', dim: '#7a7a7a' });
export const monoLight = theme('light', { bg: '#fafafa', fg: '#0a0a0a', mid: '#4a4a4a', dim: '#7a7a7a' });
