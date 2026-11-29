// Writes rust/markdown/fixtures/layout.json: where the React page (apps/web/dev/markdown.html, served by `vp dev`)
// puts each fixture's headings and paragraphs, and how tall the whole document is, in CSS pixels from the document's
// top, as Chromium lays them out (to 1/64 px). block.rs's `blocks_are_where_chromium_puts_them` checks the GPUI layout
// against it.
//
//   node rust/markdown/tools/layout.mjs http://127.0.0.1:<vp dev's port>
import fs from "node:fs"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL("../../..", import.meta.url))
const require = createRequire(path.join(root, "apps/web/package.json"))
const { chromium } = require("playwright-core")
const base = process.argv[2]
if (!base) throw new Error("pass the URL vp dev serves apps/web on")
const chromiumPath = process.env.CHROMIUM ?? "/usr/bin/chromium"
const browser = await chromium.launch(fs.existsSync(chromiumPath) ? { executablePath: chromiumPath } : {})
const out = {}
for (const doc of ["prose", "code", "more"]) {
  const page = await browser.newPage({ viewport: { width: 808, height: 900 } })
  await page.goto(`${base.replace(/\/$/, "")}/dev/markdown.html?doc=${doc}`)
  await page.waitForLoadState("networkidle")
  await page.evaluate(() => document.fonts.ready)
  out[doc] = await page.evaluate(() => {
    const prose = document.querySelector(".prose-chat")
    const top = prose.getBoundingClientRect().top
    const blocks = [...prose.querySelectorAll("p, h1, h2, h3, h4, h5, h6")].map((e) => [
      e.tagName.toLowerCase(),
      e.textContent.slice(0, 20),
      e.getBoundingClientRect().top - top,
    ])
    return { height: prose.getBoundingClientRect().height, blocks }
  })
  await page.close()
}
await browser.close()
fs.writeFileSync(path.join(root, "rust/markdown/fixtures/layout.json"), `${JSON.stringify(out, null, 1)}\n`)
console.log("wrote rust/markdown/fixtures/layout.json")
