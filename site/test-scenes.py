"""After npm run build, run python3 -B test-scenes.py with Playwright and Chromium."""
from pathlib import Path
from shutil import which
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright

root = Path(__file__).resolve().parent / "dist"
products = {
    "botd": "ecosystem",
    "Pulse": "clients",
    "Oxi": "server",
    "Heme": "harnesses",
    "memd": "protocols/memory-server",
    "Wire": "protocols",
}
origin = "https://botd.sh"
errors = []


def serve(route):
    url = urlsplit(route.request.url)
    file = (root / url.path.lstrip("/")).resolve()
    if file.is_dir():
        file /= "index.html"
    if url.hostname != "botd.sh" or not file.is_relative_to(root) or not file.is_file():
        return route.abort()
    if file.suffix == ".gif":
        errors.append(url.path)
    route.fulfill(path=file)


# All 6 Blood UI WebAssembly scenes share the 960 x 540 (480 x 270 @ 2x) pixel surface.
subject = (40, 20, 920, 520)
sizes = [(320, 680), (390, 844), (768, 1024), (1024, 768),
         (1440, 960), (1920, 1080), (3440, 1440)]


def ready(page, name):
    page.wait_for_selector(f'highlands-scene[data-product="{name}"][data-ready]')
    page.evaluate("document.fonts.ready")
    assert page.locator("highlands-scene canvas").count() == 1
    assert page.locator("highlands-scene .ui-controls button").count() >= 3
    assert not errors, errors


def layout(page, name):
    for width, height in sizes:
        page.set_viewport_size({"width": width, "height": height})
        page.evaluate("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))")
        bounds = page.locator("highlands-scene canvas").evaluate("""c => {
          const hero = c.closest("botd-relay");
          const frame = c.closest("highlands-scene").getBoundingClientRect();
          const box = c.getBoundingClientRect();
          const sx = box.width / c.width;
          return {
            proportion: Math.abs(box.height - sx * c.height) < 2,
            fullViewport: hero ? hero.getBoundingClientRect().height >= innerHeight - 2 : true,
            fillsWidth: box.width >= frame.width - 2,
            fits: document.documentElement.scrollWidth <= innerWidth
          };
        }""")
        assert all(bounds.values()), (name, width, bounds)


def pixels(page):
    return page.locator("highlands-scene canvas").evaluate("c => c.toDataURL()")


def check_fallback(browser):
    for javascript in (False, True):
        page = browser.new_page(java_script_enabled=javascript, service_workers="block")
        page.route("**/*", serve)
        if javascript:
            page.add_init_script("HTMLCanvasElement.prototype.getContext = () => null")
        page.goto(f"{origin}/pulse")
        assert page.locator("botd-relay #run").is_hidden()
        assert page.locator("botd-relay #pause").is_hidden()
        assert page.locator("highlands-scene img").is_visible()
        assert page.locator("botd-relay .guide a").get_attribute("href") == "/clients#try-pulse"
        page.close()
    print("PASS static fallback without JavaScript or canvas", flush=True)


def check(page):
    page.route("**/*", serve)
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.emulate_media(reduced_motion="reduce")
    for name, guide in products.items():
        page.goto(f"{origin}/{name.lower()}")
        ready(page, name)
        assert page.locator("#pause").inner_text() == "Resume motion"
        layout(page, name)
        page.set_viewport_size({"width": 390, "height": 844})
        before = pixels(page)
        page.wait_for_timeout(200)
        assert pixels(page) == before, name
        if name == "Oxi":
            assert page.locator("#status").inner_text() == "Waiting for approval"
        page.locator("#run").click()
        after = pixels(page)
        assert after != before, name
        if name == "Oxi":
            assert page.locator("#status").inner_text() == "Edit complete"
        page.wait_for_timeout(180)
        assert pixels(page) == after, name
        assert page.locator("#pause").inner_text() == "Resume motion"
        page.goto(f"{origin}/{guide}")
        ready(page, name)
        assert page.locator("highlands-scene a").get_attribute("href") == "/" + name.lower()
        print("PASS", name, "and", guide, flush=True)

    page.emulate_media(reduced_motion="no-preference")
    page.goto(origin)
    ready(page, "botd")
    # Click a real Blood UI hotspot inside the interactive pixel-art scene.
    before_hit = pixels(page)
    page.locator("highlands-scene .ui-controls button").first.click()
    page.wait_for_timeout(120)
    assert pixels(page) != before_hit
    page.locator("#pause").click()
    page.locator('botd-relay nav a[href="/pulse"]').click()
    ready(page, "Pulse")
    assert page.locator("#pause").inner_text() == "Resume motion"
    page.locator(".guide a").click()
    page.wait_for_url("**/clients#try-pulse")
    page.wait_for_selector("highlands-scene.ambient")
    ready(page, "Pulse")
    assert page.locator("#pause").inner_text() == "Resume motion"
    page.go_back()
    page.wait_for_selector("botd-relay #run")
    page.locator('botd-relay nav a[href="/oxi"]').click()
    ready(page, "Oxi")
    page.locator("#pause").click()
    before = pixels(page)
    page.wait_for_timeout(400)
    assert pixels(page) != before
    assert page.locator("#status").inner_text() == "Waiting for approval"
    page.emulate_media(reduced_motion="reduce")
    page.wait_for_function("document.querySelector('#pause').textContent === 'Resume motion'")
    before = pixels(page)
    page.wait_for_timeout(300)
    assert pixels(page) == before
    print("PASS interactive Blood UI hotspots, history, motion preferences and approval guard", flush=True)

    # A guide below the fold must stop painting, then resume without a reload.
    page.emulate_media(reduced_motion="no-preference")
    page.goto(f"{origin}/clients")
    ready(page, "Pulse")
    page.evaluate("window.scrollTo({top: document.body.scrollHeight, behavior: 'instant'})")
    page.wait_for_function("document.querySelector('highlands-scene').getBoundingClientRect().bottom < 0")
    page.wait_for_timeout(200)
    before = pixels(page)
    page.wait_for_timeout(400)
    assert pixels(page) == before
    page.evaluate("window.scrollTo({top: 0, behavior: 'instant'})")
    page.wait_for_timeout(600)
    assert pixels(page) != before
    assert not errors, errors
    print("PASS offscreen suspension and resume")


if __name__ == "__main__":
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=which("chromium"))
        check_fallback(browser)
        check(browser.new_page(service_workers="block"))
        browser.close()
