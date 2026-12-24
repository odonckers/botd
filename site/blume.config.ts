// The botd docs site. It renders the Markdown in ../docs, so the pages
// read the same on GitHub and at botd.sh. Colors and type live in theme.css.
import { defineConfig } from "blume";
import { ansiDark, ansiLight } from "./ansi-themes";

// Blume's default faces, Inter for text and a mono for code, read from
// local files so the build fetches no fonts and readers ask no font host.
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
  description: "Run bots on your own server and build clients with open protocols.",
  logo: { image: "/logo.svg", text: "" },
  content: { root: "../docs" },
  github: { owner: "odonckers", repo: "botd", branch: "main", dir: "docs" },
  theme: {
    mode: "dark",
    toggle: false,
    accent: { light: "#0b5cad", dark: "#ff6577" },
    background: { light: "#ffffff", dark: "#09090b" },
    radius: "md",
    fonts: { display: inter, body: inter, mono: jetbrainsMono },
  },
  markdown: { code: { theme: { light: ansiLight, dark: ansiDark } } },
  // Four sections in reading order, each named with one noun and opened by
  // a root page of the same title. Pages that do a task are titled with a
  // verb ("Install botd"); every other page with a noun ("Commands").
  // Status, plans and the brand live in the repository.
  navigation: {
    actions: [
      { label: "Guides", href: "/basics" },
      { label: "Ecosystem", href: "/ecosystem" },
      { label: "Protocols", href: "/protocols" },
    ],
    sidebar: [
      { label: "Basics", root: "/basics", items: ["/install", "/first-task", "/clients", "/working-with-bots", "/server", "/docker", "/setup", "/backup", "/upgrading"] },
      { label: "Architecture", root: "/concepts", items: ["/ecosystem", "/why", "/household", "/architecture", "/turn-lifecycle"] },
      { label: "Reference", root: "/reference", items: ["/glossary", "/commands", "/configuration", "/souls", "/harnesses"] },
      {
        label: "Protocols",
        root: "/protocols",
        items: [
          "/libraries",
          "/protocols/front-end",
          "/protocols/memory-server",
          "/specs/wire",
          "/specs/wire/framing",
          "/specs/wire/frames",
          "/specs/wire/tcp",
          "/specs/wire/notifications",
          "/specs/wire/contacts",
          "/specs/wire/bot-editor",
          "/specs/agent-tools",
          "/specs/priming",
          "/specs/memory",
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
    { from: "/claude-plan", to: "/harnesses#claude", status: 301 },
    { from: "/providers", to: "/harnesses", status: 301 },
    { from: "/status", to: "https://github.com/odonckers/botd/blob/main/ROADMAP.md#status", status: 301 },
    { from: "/files", to: "https://github.com/odonckers/botd/blob/main/plans/files.md", status: 301 },
    { from: "/task-order", to: "https://github.com/odonckers/botd/blob/main/plans/task-order.md", status: 301 },
    { from: "/sdks", to: "https://github.com/odonckers/botd/blob/main/plans/sdks.md", status: 301 },
    { from: "/bitloop", to: "https://github.com/odonckers/heme", status: 301 },
    { from: "/specs/conversation", to: "https://github.com/odonckers/heme/blob/main/docs/conversation.md", status: 301 },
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
    { from: "/botmemd", to: "https://github.com/odonckers/memd", status: 301 },
    { from: "/memory/botmemd", to: "https://github.com/odonckers/memd", status: 301 },
    { from: "/guides", to: "/commands", status: 301 },
    { from: "/build", to: "/protocols", status: 301 },
    { from: "/build/front-end", to: "/protocols/front-end", status: 301 },
    { from: "/build/memory-server", to: "/protocols/memory-server", status: 301 },
    { from: "/specs", to: "/protocols#specifications", status: 301 },
    { from: "/ask", to: "/commands#botd-ask", status: 301 },
    { from: "/bots", to: "/concepts#bots", status: 301 },
    { from: "/memory", to: "/commands#botd-memory", status: 301 },
    { from: "/tasks", to: "/commands#botd-run", status: 301 },
    { from: "/trust", to: "/commands#botd-project", status: 301 },
    { from: "/log", to: "/commands#botd-log", status: 301 },
    { from: "/workflows", to: "/working-with-bots", status: 301 },
    { from: "/workflows/rex", to: "https://github.com/odonckers/pulse", status: 301 },
    { from: "/workflows/terminal", to: "https://github.com/odonckers/pulse", status: 301 },
    { from: "/tools", to: "https://github.com/odonckers/pulse", status: 301 },
  ],
});
