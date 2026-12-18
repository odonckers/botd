// The botd docs site. It renders the Markdown in ../docs, so the pages
// read the same on GitHub and at botd.sh. Colors and type live in theme.css.
import { defineConfig } from "blume";
import { ansiDark, ansiLight } from "./ansi-themes";

// Blume's default faces, Inter for text and a mono for code, read from
// local files so the build fetches no fonts and readers ask no font host.
// The code face is JetBrains Mono, the face of the logo.
const files = "./node_modules/@fontsource-variable";
const inter = {
  name: "Inter",
  variants: [
    { src: `${files}/inter/files/inter-latin-wght-normal.woff2`, weight: "100..900", style: "normal" },
    { src: `${files}/inter/files/inter-latin-wght-italic.woff2`, weight: "100..900", style: "italic" },
  ],
} as const;
const jetbrainsMono = {
  name: "JetBrains Mono",
  fallback: "mono",
  variants: [{ src: `${files}/jetbrains-mono/files/jetbrains-mono-latin-wght-normal.woff2`, weight: "100..800", style: "normal" }],
} as const;

export default defineConfig({
  title: "botd",
  description: "Agents as a service of your operating system: a daemon anyone can attach to, defined by open protocols, with memory you own.",
  logo: { image: "/logo.svg", text: "" },
  content: { root: "../docs" },
  github: { owner: "odonckers", repo: "botd", branch: "main", dir: "docs" },
  theme: {
    accent: { light: "#0b5cad", dark: "#5fafff" },
    background: { light: "#ffffff", dark: "#0a0a0a" },
    radius: "md",
    fonts: { display: inter, body: inter, mono: jetbrainsMono },
  },
  markdown: { code: { theme: { light: ansiLight, dark: ansiDark } } },
  // The sidebar is sorted by kind of page, so each section can take more
  // pages without a rename: do something first, then the ideas behind botd,
  // lookups (every command on one page), and building your own part of botd
  // on its protocols. Status, plans and the brand live in the repository.
  // The landing page routes each kind of reader to one of them.
  navigation: {
    sidebar: [
      { label: "Get started", items: ["/install", "/first-task", "/setup", "/working-with-bots"] },
      { label: "Architecture", root: "/concepts", items: ["/why", "/architecture"] },
      { label: "Reference", root: "/reference", items: ["/commands", "/configuration", "/souls", "/providers", "/botmemd"] },
      {
        label: "Build on botd",
        root: "/build",
        items: [
          "/build/front-end",
          "/build/memory-server",
          {
            label: "Specifications",
            root: "/specs",
            items: [
              "/specs/wire",
              "/specs/wire/framing",
              "/specs/wire/frames",
              "/specs/agent-tools",
              "/specs/priming",
              "/specs/memory",
            ],
          },
        ],
      },
    ],
  },
  // Nothing is recorded: no analytics, so no "was this helpful" rating.
  feedback: false,
  // One share card for every page, so the build fetches no card fonts.
  seo: { og: { image: "/social-card.png" } },
  deployment: { site: "https://botd.sh" },
  // Pages that moved keep their old addresses working.
  redirects: [
    { from: "/about", to: "/concepts", status: 301 },
    { from: "/claude-plan", to: "/providers#claude", status: 301 },
    { from: "/status", to: "https://github.com/odonckers/botd/blob/main/ROADMAP.md#status", status: 301 },
    { from: "/files", to: "https://github.com/odonckers/botd/blob/main/plans/files.md", status: 301 },
    { from: "/skills", to: "https://github.com/odonckers/botd/blob/main/plans/skills.md", status: 301 },
    { from: "/marketplace", to: "https://github.com/odonckers/botd/blob/main/plans/marketplace.md", status: 301 },
    { from: "/workflows/machines", to: "https://github.com/odonckers/botd/blob/main/plans/machines.md", status: 301 },
    { from: "/brand", to: "https://github.com/odonckers/botd/blob/main/BRAND.md", status: 301 },
    { from: "/keys", to: "/configuration#default-keys", status: 301 },
    { from: "/protocol", to: "/specs/wire", status: 301 },
    { from: "/protocol/framing", to: "/specs/wire/framing", status: 301 },
    { from: "/protocol/frames", to: "/specs/wire/frames", status: 301 },
    { from: "/protocol/agent-tools", to: "/specs/agent-tools", status: 301 },
    { from: "/memory/priming", to: "/specs/priming", status: 301 },
    { from: "/memory/protocol", to: "/specs/memory", status: 301 },
    { from: "/memory/botmemd", to: "/botmemd", status: 301 },
    { from: "/guides", to: "/commands", status: 301 },
    { from: "/ask", to: "/commands#bot-ask", status: 301 },
    { from: "/bots", to: "/concepts#bots", status: 301 },
    { from: "/memory", to: "/commands#bot-memory", status: 301 },
    { from: "/tasks", to: "/commands#bot-run", status: 301 },
    { from: "/trust", to: "/commands#bot-project", status: 301 },
    { from: "/log", to: "/commands#bot-log", status: 301 },
    { from: "/workflows", to: "/working-with-bots", status: 301 },
    { from: "/workflows/rex", to: "/working-with-bots#in-rex-or-any-terminal", status: 301 },
    { from: "/workflows/terminal", to: "/working-with-bots#in-rex-or-any-terminal", status: 301 },
    { from: "/tools", to: "/working-with-bots#your-own-tools", status: 301 },
  ],
});
