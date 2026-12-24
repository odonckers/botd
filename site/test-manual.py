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
        self.feed(path.read_text(encoding="utf-8"))
        self.close()

    def handle_starttag(self, tag, attrs):
        fields = dict(attrs)
        if fields.get("id"):
            self.ids.add(fields["id"])
        if tag == "a" and fields.get("href"):
            self.links.add(fields["href"])


def sidebar_routes(items):
    for item in items:
        if item.get("route"):
            yield item["route"]
        yield from sidebar_routes(item.get("children", []))


def check(root):
    def read(name):
        return json.loads((root / name).read_text(encoding="utf-8"))

    entries = read("api/docs/pages.json")["pages"]
    pages = {e["route"]: Page(root / e["route"].strip("/") / "index.html") for e in entries}
    errors = []
    routes = set(sidebar_routes(read("api/docs/navigation.json")["sidebar"]))
    for route in sorted(pages.keys() - routes - {"/"}):
        errors.append(f"Missing from sidebar: {route}")

    # These bookmarks predate the new headings. They have no incoming link
    # in the current manual, so the normal link checker cannot see them.
    bookmarks = {
        "/": ["the-move-to-blood", "use-botd", "build-on-wire"],
        "/oxi": ["follow-the-oxi-plans"],
        "/first-task": ["1-say-hello-to-chief", "4-see-every-step-it-took"],
    }
    for route, fragments in bookmarks.items():
        for fragment in fragments:
            if fragment not in pages[route].ids:
                errors.append(f"Missing bookmark: {route}#{fragment}")

    redirects = read("blume-redirects.json")
    links = {(route, href) for route, page in pages.items() for href in page.links}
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
