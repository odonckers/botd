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

const replay = {
  label: "Replay a tool denial offline",
  href: "https://github.com/odonckers/heme/blob/main/runner/README.md#reproduce",
};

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
  // Keep product overviews, procedures, protocol contracts and rationale distinct.
  navigation: {
    actions: [
      { label: "Get started", href: "/basics" },
      { label: "Products", href: "/ecosystem" },
      { label: "Build", href: "/protocols" },
      { label: "Reference", href: "/reference" },
      { label: "Help", href: "/help" },
    ],
    sidebar: [
      {
        label: "Get started",
        root: "/basics",
        items: [
          { label: "Try Pulse offline", href: "https://github.com/odonckers/pulse#try-pulse-offline" },
          { label: "Join a server", root: "/join" },
          "/install",
          { label: "Connect a model", root: "/setup" },
        ],
      },
      {
        label: "Tutorials",
        items: [
          "/first-task",
          { label: "Read the bot directory", href: "/wire#read-the-bot-directory" },
          { label: "Build a Wire client", root: "/protocols/front-end" },
          { label: "Test a memory server", root: "/protocols/memory-server" },
          "/peer-lab",
          replay,
        ],
      },
      {
        label: "How-to guides",
        items: [
          { label: "Open a conversation", root: "/clients" },
          { label: "Resume a task", href: "/first-task#resume-a-task" },
          { label: "Work with bots", root: "/working-with-bots" },
          { label: "Run a server", root: "/server" },
          { label: "Pair or revoke a device", href: "/server#remote-access" },
          { label: "Run botd in Docker", root: "/docker" },
          "/backup",
          { label: "Verify a restore", href: "/backup#restore" },
          "/upgrading",
        ],
      },
      {
        label: "Products",
        root: "/ecosystem",
        items: [
          "/botd", "/pulse", "/oxi", "/heme", "/memd",
          { label: "botlib", href: "https://github.com/odonckers/botlib" },
          { label: "memlib", href: "https://github.com/odonckers/memlib" },
        ],
      },
      {
        label: "Concepts",
        root: "/concepts",
        items: [
          "/why", "/turn-lifecycle",
          { label: "Who can see the household budget?", root: "/household" },
          "/architecture", "/wire", "/glossary",
        ],
      },
      {
        label: "Build",
        root: "/protocols",
        items: [
          {
            label: "SDKs",
            root: "/libraries",
            items: [
              { label: "Blood for Wire", href: "https://github.com/odonckers/botlib/tree/main/blood" },
              { label: "Blood for memory", href: "https://github.com/odonckers/memlib/blob/main/blood/README.md" },
              { label: "Go", href: "https://github.com/odonckers/botlib/tree/main/go" },
              { label: "Python", href: "/libraries#read-a-snapshot" },
              { label: "Rust", href: "https://github.com/odonckers/botd/tree/main/crates/botd-client" },
              { label: "Swift", href: "https://github.com/odonckers/botlib#swift" },
              { label: "TypeScript", href: "https://github.com/odonckers/botlib/tree/main/typescript" },
            ],
          },
          { label: "Read the bot directory", href: "/wire#read-the-bot-directory" },
          replay,
        ],
      },
      {
        label: "Specifications",
        items: [
          "/specs/wire",
          "/specs/wire/conformance",
          "/specs/wire/recovery",
          { label: "Wire framing and encoding", root: "/specs/wire/framing" },
          { label: "Reconnect and resume a Wire stream", href: "/specs/wire/framing#reconnecting-a-client" },
          { label: "Wire message types", root: "/specs/wire/frames" },
          "/specs/wire/tcp", "/specs/wire/notifications", "/specs/wire/contacts",
          "/specs/wire/bot-editor", "/specs/agent-tools",
          { label: "Priming requests and budgets", root: "/specs/priming" },
          { label: "Memory REST API", root: "/specs/memory" },
          { label: "Memory REST responses and errors", href: "/specs/memory#replaying-the-public-examples" },
          "/specs/peer",
          { label: "Conversation files", href: "https://github.com/odonckers/heme/blob/main/docs/conversation.md" },
        ],
      },
      {
        label: "Program reference",
        root: "/reference",
        items: [
          { label: "botd commands", root: "/commands" },
          { label: "botd log filters", href: "/commands#botd-log" },
          "/configuration", "/harnesses", "/souls",
          { label: "Pulse controls", href: "https://github.com/odonckers/pulse#review-requests" },
          { label: "memd settings", href: "https://github.com/odonckers/memd#configuration" },
        ],
      },
      {
        label: "Help",
        root: "/help",
        items: [
          { label: "Command missing from help", href: "/help#missing-command" },
          { label: "Cannot connect", href: "/help#connection" },
          { label: "Read-only access", href: "/help#read-only-access" },
          { label: "Outcome unknown", href: "/help#outcome-unknown" },
          { label: "Unknown method", href: "/help#unknown-method" },
          { label: "Missing memories after restore", href: "/help#restore" },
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
    { from: "/sdks", to: "/libraries", status: 301 },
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
