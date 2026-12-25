"""Run after npm run build. Check the published manual, including machine links."""
from html.parser import HTMLParser
import json
from pathlib import Path
import sys
from urllib.parse import unquote, urljoin, urlsplit


class Page(HTMLParser):
    def __init__(self, path):
        super().__init__()
        self.ids = set()
        self.links = set()
        self.article = set()
        self.in_article = False
        self.feed(path.read_text(encoding="utf-8"))
        self.close()

    def handle_starttag(self, tag, attrs):
        fields = dict(attrs)
        if fields.get("id"):
            self.ids.add(fields["id"])
        if tag == "article":
            self.in_article = True
        if tag == "a" and fields.get("href"):
            self.links.add(fields["href"])
            if self.in_article:
                self.article.add(fields["href"])

    def handle_endtag(self, tag):
        if tag == "article":
            self.in_article = False


# The sidebar is also published for machine readers. Exercise the labels
# together with their destinations so a valid but unrelated URL fails.
GITHUB = "https://github.com/odonckers/"
PULSE = GITHUB + "pulse#try-pulse-offline"
HEME = GITHUB + "heme/blob/main/runner/README.md#reproduce"
MEMLIB = GITHUB + "memlib/blob/main/blood/README.md"
TASKS = {
    "Get started / Try Pulse offline": PULSE,
    "Get started / Join a server": "/join",
    "How-to guides / Resume a task": "/first-task#resume-a-task",
    "Concepts / Who can see the household budget?": "/household",
    "How-to guides / Run botd in Docker": "/docker",
    "How-to guides / Pair or revoke a device": "/server#remote-access",
    "How-to guides / Verify a restore": "/backup#restore",
    "Help / Command missing from help": "/help#missing-command",
    "Help / Outcome unknown": "/help#outcome-unknown",
    "Help / Unknown method": "/help#unknown-method",
    "Tutorials / Read the bot directory": "/wire#read-the-bot-directory",
    "Tutorials / Test a memory server": "/protocols/memory-server",
    "Specifications / Reconnect and resume a Wire stream": "/specs/wire/framing#reconnecting-a-client",
    "Specifications / Memory REST responses and errors": "/specs/memory#replaying-the-public-examples",
    "Build / SDKs / Python": "/libraries#read-a-snapshot",
    "Build / SDKs / Blood for memory": MEMLIB,
    "Program reference / botd log filters": "/commands#botd-log",
    "Tutorials / Replay a tool denial offline": HEME,
}


def sidebar_routes(items, prefix=()):
    for item in items:
        path = (*prefix, item["label"])
        if item.get("route"):
            yield " / ".join(path), item["route"]
        yield from sidebar_routes(item.get("children", []), path)


def check(root):
    def read(name):
        return json.loads((root / name).read_text(encoding="utf-8"))

    entries = read("api/docs/pages.json")["pages"]
    pages = {e["route"]: Page(root / e["route"].strip("/") / "index.html") for e in entries}
    errors = []
    nav = read("api/docs/navigation.json")
    tree = dict(sidebar_routes(nav["sidebar"]))
    routes = set(tree.values())
    for route, phrases in {
        "/help": ("Do not resend", "inspection only", "subscribe_management"),
        "/join": ("fingerprint", "observer"),
    }.items():
        body = read(f"api/docs/pages{route}.json")["markdown"]
        for phrase in phrases:
            if phrase not in body:
                errors.append(f"{route} missing guidance: {phrase}")
    for label, target in TASKS.items():
        if tree.get(label) != target:
            errors.append(f"{label} should open {target}, got {tree.get(label)}")
    for label, href in {
        "Build / Replay a tool denial offline": HEME,
        "Build / Read the bot directory": TASKS["Tutorials / Read the bot directory"],
        "Specifications / Priming requests and budgets": "/specs/priming",
    }.items():
        if tree.get(label) != href:
            errors.append(f"{label} should open {href}")
    for label in tree:
        if label.count(" / ") > 2:
            errors.append(f"Too many choices: {label}")
    for label, route in [("Help", "/help"), ("Build", "/protocols")]:
        if tree.get(label) != route or {"label": label, "href": route} not in nav["actions"]:
            errors.append(f"Header and sidebar must both offer {label} at {route}")
    for route in ("/", "/basics"):
        for href in (PULSE, "/join", "/install"):
            if href not in pages[route].article:
                errors.append(f"{route} needs a direct link to {href}")
    for route in ("/", "/botd"):
        if "/basics" not in pages[route].article or "/basics#choose-a-version" in pages[route].article:
            errors.append(f"{route} must start at the top of Get started")
    for route, href in [
        ("/heme", HEME),
        ("/memd", MEMLIB),
        ("/oxi", GITHUB + "oxi/blob/main/apps/oxi/build-mac.sh"),
        ("/pulse", PULSE),
        ("/pulse", "/help#outcome-unknown"),
        ("/help", "/install#start"),
        ("/join", "/help#missing-command"),
        ("/", "/setup#connect-a-model"),
        ("/", "/first-task"),
    ]:
        if href not in pages[route].article:
            errors.append(f"{route} needs a link to {href}")
    for route in sorted(pages.keys() - routes - {"/"}):
        errors.append(f"Missing from sidebar: {route}")

    # These bookmarks predate the new headings. They have no incoming link
    # in the current manual, so the normal link checker cannot see them.
    bookmarks = {
        "/": ["the-move-to-blood", "use-botd", "build-on-wire"],
        "/oxi": ["follow-the-oxi-plans"],
        "/first-task": ["1-say-hello-to-chief", "3-read-the-task", "4-see-every-step-it-took"],
        "/basics": ["choose-a-version", "try-the-source-version"],
    }
    for route, fragments in bookmarks.items():
        for fragment in fragments:
            if fragment not in pages[route].ids:
                errors.append(f"Missing bookmark: {route}#{fragment}")

    redirects = read("blume-redirects.json")
    if {"from": "/sdks", "to": "/libraries", "status": 301} not in redirects:
        errors.append("Redirect /sdks directly to /libraries")
    sdk = Page(root / "sdks/index.html")
    if sdk.links != {"/libraries"}:
        errors.append("The static SDK redirect must lead straight to the chooser")
    links = {(route, href) for route, page in pages.items() for href in page.links}
    links.update(("/", route) for route in routes)
    links.update((r["from"], r["to"]) for r in redirects)
    links.update(("/", e[key]) for e in entries for key in ("markdownUrl", "json"))
    links.update(("/", path) for path in ("/install.sh", "/llms.txt", "/llms-full.txt"))
    for source, href in sorted(links):
        url = urlsplit(urljoin("https://botd.sh" + source, href))
        if url.hostname != "botd.sh":
            continue
        path = unquote(url.path).rstrip("/") or "/"
        if path in pages:
            if url.fragment and unquote(url.fragment) not in pages[path].ids:
                errors.append(f"{source} links to missing fragment {href}")
        elif not (root / path.lstrip("/")).is_file():
            errors.append(f"{source} links to missing page or file {href}")
    if errors:
        sys.exit("\n".join(errors))
    print(f"Checked {len(pages)} pages, {len(routes)} sidebar routes and {len(redirects)} redirects")


if __name__ == "__main__":
    check(Path(__file__).parent / "dist")
