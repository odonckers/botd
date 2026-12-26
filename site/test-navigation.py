"""After building, run python3 -B test-navigation.py [screenshot-directory].

Use the generated entry points and search index with Chromium and Playwright.
External package links are checked without leaving the local build.
"""
from pathlib import Path
from runpy import run_path
from shutil import which
import sys
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright

site = Path(__file__).resolve().parent
root = site / "dist"
contract = run_path(str(site / "test-manual.py"))
origin = "https://botd.sh"
output = Path(sys.argv[1]) if len(sys.argv) > 1 else None


def serve(route):
    url = urlsplit(route.request.url)
    path = (root / url.path.lstrip("/")).resolve()
    if path.is_dir():
        path /= "index.html"
    if url.hostname != "botd.sh" or not path.is_relative_to(root) or not path.is_file():
        return route.abort()
    route.fulfill(path=path)


def capture(page, name):
    if output:
        output.mkdir(parents=True, exist_ok=True)
        page.screenshot(path=output / f"{name}-{page.viewport_size['width']}.png")


def check(page, width):
    page.set_default_timeout(6000)
    page.route("**/*", serve)
    page.goto(origin)
    page.evaluate("document.fonts.ready")
    start = page.locator('.botd-home a[href="/basics"]')
    capture(page, "home")
    start.scroll_into_view_if_needed()
    capture(page, "actions")
    start.press("Enter")
    page.wait_for_url(origin + "/basics")
    page.locator("article h1").wait_for()
    page.evaluate("document.fonts.ready")
    # Check the viewport before any Playwright click can scroll a link into view.
    for href in (contract["PULSE"], "/join", "/install"):
        choice = page.locator(f'article a[href="{href}"]').first
        page.wait_for_function("""a => {
            const r = a.getBoundingClientRect();
            return a.contains(document.elementFromPoint(r.x + r.width/2, r.y + r.height/2));
        }""", arg=choice.element_handle())
    capture(page, "basics")
    drawer = page.get_by_role("button", name="Toggle navigation")
    if drawer.is_visible():
        drawer.press("Enter")
    nav = page.locator("[data-blume-nav-tree]")
    nav.wait_for()
    for label, href in contract["TASKS"].items():
        leaf = label.split(" / ")[-1]
        links = nav.locator(f'a[href="{href}"]')
        assert leaf in [text.strip() for text in links.all_text_contents()], (width, label, href)
    for scale in (100, 200):
        page.evaluate("size => document.documentElement.style.fontSize = size", f"{scale}%")
        clipped = nav.locator("a, .truncate").evaluate_all("""items => items
            .filter(a => a.scrollWidth > a.clientWidth + 1 || a.scrollHeight > a.clientHeight + 1)
            .map(a => a.textContent.trim())""")
        assert not clipped, (width, scale, clipped)
        nav.locator('a[href="/specs/wire/framing#reconnecting-a-client"]').scroll_into_view_if_needed()
        capture(page, f"navigation-{scale}")
    page.evaluate("document.documentElement.style.removeProperty('font-size')")
    if drawer.is_visible():
        page.keyboard.press("Escape")
    page.keyboard.press("Control+k")
    search = page.get_by_role("combobox", name="Search docs")
    search.fill("Join an existing server")
    result = page.locator('#blume-search-listbox [role="option"]').first
    result.filter(has_text="Join an existing server").wait_for()
    capture(page, "search")
    search.press("Enter")
    page.wait_for_url(origin + "/join")
    page.locator("article h1").wait_for()
    capture(page, "join")
    for route in ("/sdks", "/sdks/"):
        page.goto(origin + route)
        page.wait_for_url(origin + "/libraries")
        page.locator("article h1").wait_for()
        assert page.locator('link[rel="canonical"]').get_attribute("href").rstrip("/") == origin + "/libraries"
    capture(page, "libraries")
    page.goto(origin + "/help")
    if drawer.is_visible():
        drawer.click()
    nav.locator('a[href="/help#outcome-unknown"]').click()
    page.wait_for_url(origin + "/help#outcome-unknown")
    page.wait_for_function("""() => {
        const answer = document.querySelector("article #outcome-unknown + p");
        if (!answer || document.documentElement.hasAttribute("data-blume-nav-open")) return false;
        const r = answer.getBoundingClientRect();
        return answer.contains(document.elementFromPoint(r.x + 8, r.y + 8));
    }""")
    capture(page, "help")
    print(f"PASS {width}px first use, sidebar, keyboard search and SDK aliases")


with sync_playwright() as driver:
    browser = driver.chromium.launch(executable_path=which("chromium"))
    for width, height in ((320, 680), (390, 844), (1440, 900)):
        check(browser.new_page(viewport={"width": width, "height": height}), width)
    browser.close()
