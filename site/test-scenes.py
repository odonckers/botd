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


def check(page):
    page.route("**/*", serve)
    page.on("pageerror", lambda error: errors.append(str(error)))
    for name, guide in products.items():
        for path in (name.lower(), guide):
            page.goto(f"{origin}/{path}")
            scene = page.locator("highlands-scene")
            assert scene.count() == 1, path
            assert scene.get_attribute("data-product") == name
            canvas = scene.locator("canvas")
            assert canvas.count() == 1, path
            page.wait_for_function("document.querySelector('highlands-scene').hasAttribute('data-ready')")
            assert canvas.evaluate("c => c.width * c.clientHeight - c.height * c.clientWidth < c.width")
            assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=which("chromium"))
        check(browser.new_page(service_workers="block"))
        browser.close()
