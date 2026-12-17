// Code themes in a terminal's colors: gray text, with the ANSI colors for
// keywords, strings, numbers, functions and types. The values match the
// --botd-ansi-* tokens in theme.css: bright on dark pages, deep on light ones.
type Colors = Record<"bg" | "fg" | "dim" | "red" | "green" | "yellow" | "blue" | "magenta" | "cyan", string>;

const theme = (type: "dark" | "light", c: Colors) => ({
  name: `botd-${type}`,
  type,
  colors: {
    'editor.background': c.bg,
    'editor.foreground': c.fg,
  },
  tokenColors: [
    { scope: ['comment', 'punctuation.definition.comment'], settings: { foreground: c.dim, fontStyle: 'italic' } },
    { scope: ['string', 'markup.inline.raw'], settings: { foreground: c.green } },
    { scope: ['constant', 'constant.numeric', 'constant.language'], settings: { foreground: c.yellow } },
    { scope: ['keyword', 'storage', 'entity.name.tag'], settings: { foreground: c.magenta } },
    { scope: ['entity.name.function', 'support.function', 'variable.function'], settings: { foreground: c.blue } },
    { scope: ['entity.name.type', 'support.type', 'entity.name.section', 'support.type.property-name'], settings: { foreground: c.cyan } },
    { scope: ['invalid', 'markup.deleted'], settings: { foreground: c.red } },
    { scope: ['markup.inserted'], settings: { foreground: c.green } },
    { scope: ['punctuation', 'meta.brace'], settings: { foreground: c.dim } },
    { scope: ['markup.underline.link'], settings: { fontStyle: 'underline' } },
  ],
});

export const ansiDark = theme('dark', {
  bg: '#0a0a0a', fg: '#ececec', dim: '#8f8f8f',
  red: '#ff5f5f', green: '#5fd75f', yellow: '#ffd75f', blue: '#5fafff', magenta: '#d787ff', cyan: '#5fd7d7',
});
export const ansiLight = theme('light', {
  bg: '#fafafa', fg: '#1c1c1c', dim: '#5c5c5c',
  red: '#c41a16', green: '#157030', yellow: '#8a5a00', blue: '#0b5cad', magenta: '#8b2fb0', cyan: '#0b6e78',
});
