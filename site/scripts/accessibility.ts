// The built site includes the real Svelte window with a simulated iPhone.
// Exercise the keyboard path from the page into the window and back out.
import assert from "node:assert/strict"
import { fileURLToPath } from "node:url"
import { chromium, type Locator } from "playwright"
import { site, url } from "../src/site.ts"

/// Wait for the browser to finish moving focus before sending another key.
async function focused(control: Locator) {
    await control.and(page.locator(":focus")).waitFor()
}

const browser = await chromium.launch()
const page = await browser.newPage({
    viewport: { width: 320, height: 256 },
    userAgent: "iPhone",
})
page.setDefaultTimeout(5000)
const origin = "http://site.local"
const dist = new URL("../dist/", import.meta.url)

try {
    await page.route(origin + "/**", (route) => {
        const path = new URL(route.request().url()).pathname.slice(
            site.base.length,
        )
        // Help links from the app omit the trailing slash.
        const file = path.includes(".")
            ? path
            : path.replace(/\/?$/, "/index.html")
        return route.fulfill({ path: fileURLToPath(new URL("." + file, dist)) })
    })

    for (const path of [
        "/",
        "/download/",
        "/help/",
        "/help/getting-started/",
        "/help/using/",
        "/help/troubleshooting/",
        "/privacy/",
        "/404.html",
    ]) {
        await page.goto(origin + url(path))
        await page.evaluate(() => document.fonts.ready)
        assert.equal(
            await page.getByRole("heading", { level: 1 }).count(),
            1,
            path,
        )
        assert.ok(
            await page.evaluate(
                () => document.documentElement.scrollWidth <= innerWidth,
            ),
            path,
        )
        await page.keyboard.press("Tab")
        await focused(page.getByRole("link", { name: "Skip to main content" }))
        await page.keyboard.press("Enter")
        await focused(page.getByRole("main"))

        if (path === "/") {
            const demo = page.frameLocator("iframe[data-demo=live]")
            await demo.locator("[data-first]").waitFor({ state: "detached" })
            /// Change the filter by keyboard and wait for the app's reply.
            async function favorites(checked: boolean) {
                await demo
                    .getByRole("button", { name: "Options", exact: true })
                    .press("Enter")
                const name = "Only favorites"
                await demo
                    .getByRole("checkbox", { name, checked: !checked })
                    .press("Space")
                const filter = demo.getByRole("checkbox", { name, checked })
                await filter.waitFor()
                assert.equal(
                    await filter.getByText("This session").isVisible(),
                    checked,
                )
                await filter.press("Escape")
                await demo.getByRole("dialog").waitFor({ state: "hidden" })
            }
            await demo.getByRole("button", { name: "Import 312" }).waitFor()
            await favorites(true)
            // Hold Enter across the change to Stop. The repeat belongs to
            // Import, even though Stop has just received focus.
            await demo.getByRole("button", { name: "Import 40" }).focus()
            await page.keyboard.down("Enter")
            await demo.getByRole("button", { name: "Stop" }).waitFor()
            await page.keyboard.down("Enter")
            await page.keyboard.up("Enter")
            await demo
                .getByRole("heading", { name: "Imported 40" })
                .waitFor({ timeout: 12000 })
            const note = "Originals stored only in iCloud are excluded."
            const advice = demo.getByRole("button", { name: note })
            const announcement = demo.locator("[aria-live=polite]")
            await advice.waitFor()
            assert.ok((await announcement.innerText()).includes(note))
            await demo
                .getByRole("button", { name: "Check again" })
                .press("Enter")
            for (const status of [
                "Scanning the camera roll…",
                "Reading photo details…",
                "Checking edits and originals…",
            ]) {
                await demo
                    .locator("[data-screen]")
                    .getByText(status, { exact: true })
                    .waitFor()
                assert.equal(await announcement.innerText(), status)
            }
            await demo.getByRole("heading", { name: "Up to date" }).waitFor()
            const report = await announcement.innerText()
            assert.match(report, /import history/)
            assert.ok(report.includes(note))
            // The 40 favorites stay in history. Clearing the filter should
            // offer all 272 remaining items, and restoring it should offer none.
            await favorites(false)
            await demo.getByRole("button", { name: "Import 272" }).waitFor()
            await favorites(true)
            await demo.getByRole("heading", { name: "Up to date" }).waitFor()
            await advice.press("Enter")
            await page.locator("details#icloud[open]").waitFor()
        } else if (path === "/help/getting-started/") {
            assert.ok(
                await page.getByRole("radio", { name: "Mac" }).isChecked(),
            )
            await page.getByRole("radio", { name: "Linux" }).press("Space")
            const appImage = page.getByRole("tab", { name: "AppImage" })
            await appImage.press("Home")
            const command = page.getByRole("tabpanel").locator("code")
            assert.ok(
                await command.evaluate(
                    (el) => el.scrollWidth <= el.clientWidth,
                ),
            )
            await appImage.press("ArrowRight")
            await focused(
                page.getByRole("tab", { name: ".deb", selected: true }),
            )
        } else if (path === "/help/using/") {
            const still = page.locator("iframe:visible").first()
            await still.scrollIntoViewIfNeeded()
            assert.equal(await still.getAttribute("aria-hidden"), "true")
            await still
                .contentFrame()
                .locator("main[inert]")
                .waitFor({ state: "attached" })
        }
    }

    await page.setViewportSize({ width: 400, height: 560 })
    await page.goto(origin + url("/demo/index.html"))
    await page.locator("[data-first]").waitFor({ state: "detached" })
    const options = page.getByRole("button", { name: "Options", exact: true })
    await options.press("Enter")
    const dates = page.getByRole("combobox", { name: /^Date taken/ })
    await focused(dates)
    await page.keyboard.press("Shift+Tab")
    await focused(page.getByRole("button", { name: "Close options" }))
    await page.keyboard.press("Tab")
    await focused(dates)
    await page.keyboard.press("Enter")
    await page.getByRole("dialog").getByRole("listbox").waitFor()
    // A clipped choice still appears in the accessibility tree.
    await page.getByRole("option").first().click({ trial: true })
    await page.keyboard.press("Escape")
    await page.getByRole("listbox").waitFor({ state: "hidden" })
    await focused(dates)
    await page.keyboard.press("Escape")
    await focused(options)

    await page.getByRole("button", { name: /^Import / }).press("Enter")
    await focused(page.getByRole("button", { name: "Stop" }))
    assert.match(
        await page.locator("[aria-live=polite]").innerText(),
        /Import in progress/,
    )
    await page.keyboard.press("Enter")
    await focused(page.getByRole("button", { name: /^(Continue|Import)$/ }))
} finally {
    await browser.close()
}
