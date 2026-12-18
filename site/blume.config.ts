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
  // Readers come to learn what botd is and start it, then to see how they
  // will work with it, then to look things up. The sidebar follows that:
  // start, workflows, guides, reference, then the project.
  navigation: {
    sidebar: [
      { label: "Get started", items: ["/concepts", "/why", "/architecture", "/install", "/setup", "/claude-plan"] },
      {
        label: "Workflows",
        items: ["/workflows", "/workflows/rex", "/workflows/terminal", "/workflows/machines"],
      },
      { label: "Guides", items: ["/bots", "/tasks", "/providers", "/souls", "/skills", "/marketplace", "/ask", "/files", "/tools", "/log"] },
      {
        label: "Reference",
        items: [
          "/configuration",
          "/keys",
          { label: "Wire protocol", root: "/protocol", items: ["/protocol/framing", "/protocol/frames", "/protocol/agent-tools"] },
          { label: "Memory", root: "/memory", items: ["/memory/priming", "/memory/protocol", "/memory/botmemd"] },
        ],
      },
      {
        label: "Project",
        items: [
          "/status",
        "/brand",
          { label: "Roadmap", href: "https://github.com/odonckers/botd/blob/main/ROADMAP.md" },
          { label: "Contributing", href: "https://github.com/odonckers/botd/blob/main/CONTRIBUTING.md" },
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
  redirects: [{ from: "/about", to: "/concepts", status: 301 }],
});
