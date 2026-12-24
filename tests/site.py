"""Run with Playwright and the site's loopback URL or its Pages URL."""
from pathlib import Path
import sys
from playwright.sync_api import sync_playwright

url = sys.argv[1]
with sync_playwright() as driver:
    browser = driver.chromium.launch(headless=True, channel="chrome")
    for width, height in [(1440, 980), (390, 844), (320, 720), (768, 960)]:
        page = browser.new_page(viewport={"width": width, "height": height},
                                permissions=["clipboard-read", "clipboard-write"])
        errors = []
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.goto(url, wait_until="networkidle")
        page.get_by_role("heading", name="What will you build?").wait_for(timeout=8000)
        page.screenshot(path=str(Path("/tmp") / f"cc-page-{width}.png"))
        assert page.locator(".choices button").count() == 6
        for recipe in page.locator(".choices button").all():
            recipe.click()
            page.locator("#" + recipe.get_attribute("aria-controls")).wait_for(state="visible", timeout=5000)
            assert page.locator("article:visible").count() == 1
            assert page.locator("article:visible").get_attribute("id") == recipe.get_attribute("aria-controls")
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            page.get_by_role("button", name="Copy steps").click()
            assert "cli-craft generate" in page.evaluate("navigator.clipboard.readText()")
        page.get_by_role("button", name="Copy prompt").click()
        assert "get-started.md" in page.evaluate("navigator.clipboard.readText()")
        for platform, script, other in [("windows", ".ps1", ".sh"), ("unix", ".sh", ".ps1")]:
            page.locator(f'button[data-source="install-{platform}"]').click()
            commands = page.evaluate("navigator.clipboard.readText()")
            assert script in commands and other not in commands
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        page.locator("summary").first.click()
        assert page.locator("details[open]").count() == 1
        assert not errors, errors
        print(width, "OK")
        page.close()
    browser.close()
