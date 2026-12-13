import assert from "node:assert/strict"
import fs from "node:fs"
import { readFile } from "node:fs/promises"
import http from "node:http"
import { createRequire } from "node:module"
import { pathToFileURL } from "node:url"
import { afterAll, beforeAll, describe, test } from "vite-plus/test"
import { launchOptions } from "../../../../scripts/ui-check.mjs"
import { frameDoc } from "../../src/components/task/htmlFrame.ts"
import { themedPlan } from "../../src/components/task/planTheme.ts"
import { DIAGRAM, docFrame, PLAN, planDocument, routeDocuments } from "./documents.mjs"
import { eventually, seedThread, withBoard } from "./harness.mjs"

const { chromium } = createRequire(import.meta.url)("playwright-core")
const planCss = fs.readFileSync(new URL("../../src/components/task/planTheme.css", import.meta.url), "utf8")
const summary = (fields) => fields.map((f) => `${f.name}|${f.label}|${f.answer.join("|")}|${f.touched}`)
const paras = (n) => Array.from({ length: n }, (_, i) => `<p id="b${i}">Paragraph ${i}</p>`).join("\n")
const tallPlan = (v) => themedPlan(`<h1>Version ${v}</h1><ia-html><template><div style="height:600px">tall</div></template></ia-html>\n${paras(80)}`, planCss)

async function settled(locator) {
  for (let last = null, same = 0, tries = 0; same < 3 && tries < 100; tries++) {
    await locator.page().evaluate(() => new Promise((done) => requestAnimationFrame(done)))
    const box = JSON.stringify(await locator.boundingBox())
    same = box === last ? same + 1 : 0
    last = box
  }
}

const diagramsReady = (frame, count) =>
  frame.waitForFunction(
    (n) => {
      const imgs = [...document.querySelectorAll("ia-diagram > img")]
      return imgs.length === n && imgs.every((i) => i.complete && i.naturalWidth > 0)
    },
    count,
    { timeout: 10000 },
  )

async function withDownload(page, check) {
  const downloading = page.waitForEvent("download")
  await page.getByRole("button", { name: "Download plan.html", exact: true }).click()
  const dl = await downloading
  const path = `${await dl.path()}.html`
  await dl.saveAs(path)
  const offline = await page.context().browser().newContext({ offline: true })
  try {
    const exported = await offline.newPage()
    await exported.goto(pathToFileURL(path).href)
    await check(exported, await readFile(path, "utf8"))
  } finally {
    await offline.close()
  }
}

async function show(page, html) {
  await page.route("http://localhost/plan", (route) => route.fulfill({ contentType: "text/html", body: html }))
  await page.goto("http://localhost/plan")
}

async function loadSrcdoc(page, html) {
  await page.evaluate(
    (doc) =>
      new Promise((done) => {
        const f = document.querySelector("iframe")
        f.addEventListener("load", done, { once: true })
        f.srcdoc = doc
      }),
    html,
  )
  return docFrame(page)
}

describe("plans", () => {
  const ctx = withBoard({ seed: "demo" })
  const plan = () => ctx.tasks[PLAN]
  const diagram = () => ctx.tasks[DIAGRAM]

  async function openPlan({ page, run }, { content, tab = false } = {}) {
    if (content) await routeDocuments(page, ctx.server, plan(), { document: () => planDocument(content) })
    await run([`goto /p/${ctx.project.id}?task=${plan().id}`])
    if (tab) await page.getByRole("button", { name: "plan", exact: true }).click()
    await run(["wait css=iframe"])
    const frame = docFrame(page)
    if (tab) await frame.waitForFunction(() => document.querySelector("ia-question .ia-answer, input[name], select[name], textarea[name]"))
    return frame
  }
  test("a plan is themed, its components work, and it runs to the bottom with room to scroll clear of the composer", () =>
    ctx.open(async ({ page, run }) => {
      await run([`goto /p/${ctx.project.id}?task=${plan().id}`, "wait css=iframe"])
      await page.frameLocator("iframe").first().getByRole("heading", { name: "Dark mode", exact: true }).waitFor()
      const frame = docFrame(page)
      const styles = await frame.evaluate(() => [
        getComputedStyle(document.body).backgroundColor,
        getComputedStyle(document.querySelector(".callout")).borderLeftWidth,
        getComputedStyle(document.querySelector(".pill.ok")).color,
        getComputedStyle(document.querySelector(".grid2")).display,
      ])
      assert.deepEqual(styles, ["rgb(17, 20, 27)", "4px", "rgb(111, 212, 154)", "grid"])
      await settled(page.locator("iframe"))
      await frame.locator("ia-html").scrollIntoViewIfNeeded()
      await frame.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))))
      const toggle = page.frameLocator("iframe").first().frameLocator("ia-html iframe")
      await settled(frame.locator("ia-html iframe"))
      await toggle.locator("button", { hasText: "Dark" }).click()
      await toggle.locator("button.on", { hasText: "Dark" }).waitFor()
      const [frameBox, composer] = await Promise.all([page.locator("iframe").boundingBox(), page.locator("textarea[placeholder]").boundingBox()])
      assert.ok(frameBox.y + frameBox.height > composer.y + composer.height)
      const pad = () => frame.evaluate(() => parseFloat(document.documentElement.style.paddingBottom) || 0)
      const before = await pad()
      assert.ok(before > composer.height)
      await page.locator("textarea[placeholder]").click()
      await run(["type one", "press Shift+Enter", "type two", "press Shift+Enter", "type three"])
      await eventually(async () => assert.ok((await pad()) > before))
    }))
  test("HE-122: an older plan is read only: its questions can't be answered, and nothing offers to send them", () =>
    ctx.open(async (ui) => {
      const { page } = ui
      const frame = await openPlan(ui, { tab: true })
      await frame.locator("ia-question[name=notes]").scrollIntoViewIfNeeded()
      assert.ok((await frame.locator("ia-question[name=notes] textarea").isDisabled()) && (await frame.getByLabel("Only light and dark").isDisabled()))
      const counts = await Promise.all([
        page.getByRole("button", { name: "Send answers" }).count(),
        page.getByText(/questions? answered/).count(),
        page.getByPlaceholder("Ask for changes to the plan…").count(),
      ])
      assert.deepEqual(counts, [0, 0, 0])
    }))
  test("plan diagrams render Mermaid locally, including multiple types and escaped labels", () =>
    ctx.open(async (ui) => {
      const { page, run } = ui
      const external = []
      await page.route(/^https?:\/\//, (route) => (route.request().url().startsWith(ctx.server.url) || external.push(route.request().url()), route.continue()))
      const content = `<h1>Diagrams</h1><ia-diagram title="Update flow"><pre>flowchart LR\n  A["Version &lt; 2 &amp; stable"] --&gt; B["Restart (server)"] --&gt; C["Two&lt;br/&gt;lines"]\n</pre></ia-diagram><ia-diagram><pre>sequenceDiagram\n  Board-&gt;&gt;Server: Check releases\n  Server--&gt;&gt;Board: Ready\n</pre></ia-diagram>`
      let frame = await openPlan(ui, { content })
      await diagramsReady(frame, 2)
      assert.deepEqual(external, [])
      assert.equal(await frame.locator("ia-diagram > svg").count(), 0)
      const svg = decodeURIComponent(await frame.locator("ia-diagram > img").first().getAttribute("src"))
      for (const re of [/Version &lt; 2 &amp; stable/, /Restart \(server\)/, /Two<br \/>lines/]) assert.match(svg, re)
      assert.ok(await frame.locator("ia-diagram > pre").first().isHidden())
      await run(["click Source", "gone css=iframe"])
      assert.match(await page.locator("pre").innerText(), /sequenceDiagram/)
      await run(["click Preview", "wait css=iframe"])
      frame = docFrame(page)
      await diagramsReady(frame, 2)
      await withDownload(page, async (exported, html) => {
        assert.match(html, /data:image\/svg\+xml/)
        assert.doesNotMatch(html, /<ia-diagram[^>]*>\s*<pre>/)
        await diagramsReady(exported, 2)
      })
    }))
  test("a broken Mermaid diagram shows its error and source while other diagrams and older SVG plans still display", () =>
    ctx.open(async (ui) => {
      const content = `<h1>Mixed diagrams</h1><ia-diagram><pre>flowchart LR\n  A[broken\n</pre></ia-diagram><ia-diagram><pre>flowchart LR\n  A["Works"] --&gt; B["Still works"]\n</pre></ia-diagram><ia-diagram><svg viewBox="0 0 100 30"><text x="0" y="20">Earlier plan</text></svg></ia-diagram>`
      const frame = await openPlan(ui, { content })
      await frame.getByRole("alert").waitFor()
      assert.match(await frame.getByRole("alert").innerText(), /Mermaid:.*Parse error/s)
      assert.ok(await frame.locator("ia-diagram > pre").first().isVisible())
      await diagramsReady(frame, 1)
      const [t, c] = [frame.locator("ia-diagram > svg text"), frame.locator("ia-diagram[aria-busy]")]
      assert.ok((await t.textContent()) === "Earlier plan" && (await c.count()) === 0)
      await withDownload(ui.page, async (exported) => {
        await diagramsReady(exported, 1)
        assert.ok(await exported.locator(".ia-diagram-error pre").isVisible())
        assert.match(await exported.locator(".ia-diagram-error").innerText(), /Mermaid:.*Parse error/s)
        assert.equal(await exported.locator("ia-diagram[aria-busy]").count(), 0)
      })
    }))
  test("the demo plan uses Mermaid, and the standalone diagram viewer still renders and zooms", () =>
    ctx.open(async (ui) => {
      await diagramsReady(await openPlan(ui), 1)
      await ui.run([`goto /p/${ctx.project.id}?task=${diagram().id}`, "wait css=img[alt=Diagram]", "click Zoom in"])
      assert.ok(await ui.page.getByTitle("Download the rendered diagram", { exact: true }).isVisible())
      assert.match(await ui.page.getByTitle("Fit to the width", { exact: true }).innerText(), /^\d+%$/)
    }))
  test("a standalone diagram with line breaks in its labels loads as an image", () =>
    ctx.open(async ({ page, run }) => {
      const content = 'flowchart LR\n  A["One<br/>two"] --> B["Three<br>four"]\n'
      await routeDocuments(page, ctx.server, diagram(), { document: () => ({ ...planDocument(content), label: "diagram", file: "diagram.mmd" }) })
      await run([`goto /p/${ctx.project.id}?task=${diagram().id}`, "wait css=img[alt=Diagram]"])
      await page.waitForFunction(
        () => document.querySelector("img[alt=Diagram]")?.complete && document.querySelector("img[alt=Diagram]").naturalWidth > 0,
        null,
        { timeout: 10000 },
      )
    }))
  test("the agent's last reply is closed under the plan until Summary opens it", () =>
    ctx.open(async (ui) => {
      const reply = "I rewrote the approach section around CSS custom properties."
      seedThread(ctx.server, plan(), [
        { id: "legacy:1", type: "user_message", text: "Tighten the approach section" },
        { id: "legacy:2", type: "assistant_message", text: reply },
      ])
      await openPlan(ui, { tab: true })
      await ui.run(["wait css=button[aria-expanded=false]:has-text('Summary')"])
      assert.equal(await ui.page.getByText(reply).count(), 0)
      await ui.run(["click Summary", `wait ${reply}`, "wait css=button[aria-expanded=true]:has-text('Summary')", "click Summary", `gone ${reply}`])
    }))
})

describe("plan theme", () => {
  let browser
  beforeAll(async () => (browser = await chromium.launch(launchOptions())))
  afterAll(() => browser?.close())

  const withPage = async (opts, fn) => {
    const page = await browser.newPage(opts)
    try {
      return await fn(page)
    } finally {
      await page.close()
    }
  }

  const withPlanPage = (plan, form, fn) =>
    withPage({ viewport: { width: 900, height: 1400 } }, async (page) => {
      const errors = []
      page.on("pageerror", (e) => errors.push(e.message))
      await show(
        page,
        `<iframe sandbox="allow-scripts allow-forms" style="width:880px;height:1380px;border:0"></iframe><script>window.forms=[];addEventListener("message",e=>e.data?.iaForm&&window.forms.push(e.data))</script>`,
      )
      const frame = await loadSrcdoc(page, frameDoc(themedPlan(plan, planCss, form), 0, 0))
      const last = () => page.evaluate(() => window.forms.at(-1))
      const post = (msg) => page.evaluate((m) => document.querySelector("iframe").contentWindow.postMessage(m, "*"), msg)
      await fn({ page, frame, errors, last, post })
    })

  const QUESTIONS = `<h1>Questions</h1><ia-question name="db" type="radio" title="Which database?"><p>We have to pick one.</p><option value="sqlite" selected>SQLite</option><option value="pg">Postgres <code>16</code></option></ia-question><ia-question name="pages" type="checkbox" title="Which pages?" other="Something else"><option value="home">Home</option><option value="docs" selected>Docs</option></ia-question><ia-question name="size" type="select" title="How big?"><option value="s">Small</option><option value="l">Large</option></ia-question><ia-question name="notes" type="textarea" title="Anything else?" placeholder="Optional"></ia-question><ia-question title="A question with no name or type"></ia-question><form action="https://example.com/"><table><tr data-question="Keep the cache?"><td><input type="checkbox" name="cache" value="yes"> keep</td></tr></table><label>Owner <input name="owner" value="ivan"></label><input type="submit" name="go" value="Go"></form><ia-html><template><input name="inside" value="not a question"></template></ia-html>`
  test("<ia-html> is a page of its own: its scripts work as in a page, its styles stay in it, and its frame fits it", () =>
    withPage({}, async (page) => {
      const plan = `<h1>Scripts</h1><p id="outside">outside</p><ia-html><template><style>p{color:rgb(255,0,0)}</style><p id="json"></p><p id="shared"></p><p id="ready"></p><p id="loaded"></p><p id="ext"></p><p id="module"></p><p id="ext-module"></p><p id="after-throw"></p><button id="pick" onclick="setMode('dark')">Dark</button><p id="mode"></p><script id="data" type="application/json">{"count":2}</script><script>document.getElementById("json").textContent=JSON.parse(document.getElementById("data").textContent).count</script><script>var count=2;let label="n";function twice(x){return x*2}function setMode(m){document.getElementById("mode").textContent=m}</script><script>document.getElementById("shared").textContent=label+twice(count)</script><script>document.addEventListener("DOMContentLoaded",()=>document.getElementById("ready").textContent="ready");window.addEventListener("load",()=>document.getElementById("loaded").textContent="loaded "+window.fromSrc)</script><script src="data:text/javascript,window.fromSrc='src';document.getElementById('ext').textContent='ext '+typeof count"></script><script type="module">import{n}from"data:text/javascript,export const n='module import';";document.getElementById("module").textContent=n</script><script type="module" src="data:text/javascript,document.getElementById('ext-module').textContent='ext module'"></script><script>throw new Error("optional widget failed")</script><script>document.getElementById("after-throw").textContent="after throw"</script></template></ia-html>`
      const errors = []
      page.on("pageerror", (e) => errors.push(e.message))
      page.on("console", (m) => m.type() === "error" && errors.push(m.text()))
      await show(page, themedPlan(plan, planCss))
      const frame = docFrame(page)
      assert.ok(frame)
      await frame.waitForFunction(() => document.getElementById("loaded")?.textContent && document.getElementById("ext-module")?.textContent, null, {
        timeout: 5000,
      })
      const ids = ["json", "shared", "ready", "loaded", "ext", "module", "ext-module", "after-throw"]
      const got = await frame.evaluate((xs) => xs.map((id) => document.getElementById(id).textContent), ids)
      assert.deepEqual(got, ["2", "n4", "ready", "loaded src", "ext number", "module import", "ext module", "after throw"])
      assert.deepEqual(
        errors.filter((e) => !/optional widget failed/.test(e)),
        [],
      )
      await page.frameLocator("ia-html iframe").locator("#pick").click()
      assert.equal(await frame.evaluate(() => document.getElementById("mode").textContent), "dark")
      assert.equal(await page.evaluate(() => getComputedStyle(document.getElementById("outside")).color), "rgb(227, 231, 239)")
      const colors = await frame.evaluate(() => [getComputedStyle(document.getElementById("json")).color, getComputedStyle(document.body).color])
      assert.deepEqual(colors, ["rgb(255, 0, 0)", "rgb(227, 231, 239)"])
      const inner = await frame.evaluate(() => Math.ceil(document.documentElement.getBoundingClientRect().height))
      await page.waitForFunction((h) => document.querySelector("ia-html iframe").getBoundingClientRect().height === h, inner, { timeout: 5000 })
      assert.ok(inner > 200)
    }))
  test("an <ia-html> frame fits its content offscreen, absolutely positioned content included, as it grows and shrinks", () =>
    withPage({ viewport: { width: 800, height: 600 } }, async (page) => {
      const plan = `<h1>Below the fold</h1><div style="height:2000px"></div><ia-html><template><div style="height:600px">tall</div></template></ia-html><ia-html><template><div id="w" style="position:absolute;top:0;left:0;width:300px;height:180px">widget</div></template></ia-html>`
      await show(page, themedPlan(plan, planCss))
      const heights = () => page.evaluate(() => [...document.querySelectorAll("ia-html iframe")].map((f) => f.getBoundingClientRect().height).join())
      const expect = (want) =>
        page
          .waitForFunction((w) => [...document.querySelectorAll("ia-html iframe")].map((f) => f.getBoundingClientRect().height).join() === w, want, {
            timeout: 3000,
          })
          .catch(async () => assert.equal(await heights(), want))
      await expect("600,180")
      assert.equal(await page.evaluate(() => scrollY), 0)
      const w = page.frames().filter((f) => f.parentFrame() === page.mainFrame())[1]
      await w.evaluate(() => (document.getElementById("w").style.height = "260px"))
      await expect("600,260")
      await w.evaluate(() => (document.getElementById("w").style.height = "100px"))
      await expect("600,100")
    }))
  test("a reloaded plan goes back to where it was read, with a tall <ia-html> above that place", () =>
    withPage({ viewport: { width: 800, height: 600 } }, async (page) => {
      await show(
        page,
        `<iframe sandbox="allow-scripts" style="width:800px;height:600px;border:0"></iframe><script>addEventListener("message",e=>typeof e.data?.iaScroll==="number"&&(window.lastScroll=e.data.iaScroll))</script>`,
      )
      let frame = await loadSrcdoc(page, frameDoc(tallPlan(1), 0, 0))
      await frame.waitForFunction(() => document.querySelector("ia-html iframe").getBoundingClientRect().height === 600, null, { timeout: 3000 })
      await frame.evaluate(() => document.getElementById("b40").scrollIntoView())
      const top = await frame.evaluate(() => document.getElementById("b40").getBoundingClientRect().top)
      await page.waitForFunction(() => window.lastScroll > 600, null, { timeout: 3000 })
      frame = await loadSrcdoc(page, frameDoc(tallPlan(2), await page.evaluate(() => window.lastScroll), 0))
      await page.waitForTimeout(1500)
      assert.equal(await frame.evaluate(() => document.querySelector("ia-html iframe").getBoundingClientRect().height), 600)
      const after = await frame.evaluate(() => document.getElementById("b40").getBoundingClientRect().top)
      assert.ok(Math.abs(after - top) <= 2, `b40 at ${after}, was at ${top}`)
    }))
  test("a reloaded plan goes back to its place even when its load takes longer than the hold after it", async () => {
    const own = await chromium.launch({ ...launchOptions(), args: ["--disable-features=IsolateSandboxedIframes"] })
    const srv = http.createServer((_req, res) =>
      res.writeHead(200, { "content-type": "text/html" }).end(`<iframe sandbox="allow-scripts" style="width:800px;height:600px;border:0"></iframe>`),
    )
    await new Promise((done) => srv.listen(0, "127.0.0.1", done))
    try {
      const lib = "https://cdn.jsdelivr.net/npm/slow-lib@1/slow.js"
      const doc = frameDoc(themedPlan(`<h1>Slow</h1>${paras(120)}<script async src="${lib}"></script>`, planCss), 2000, 0)
      const page = await own.newPage({ viewport: { width: 800, height: 600 } })
      await page.route(lib, (route) => setTimeout(() => route.fulfill({ contentType: "text/javascript", body: "window.slow = true" }).catch(() => {}), 4000))
      await page.goto(`http://127.0.0.1:${srv.address().port}/`)
      const started = Date.now()
      const frame = await loadSrcdoc(page, doc)
      assert.ok(Date.now() - started > 3500)
      await page.waitForTimeout(200)
      assert.equal(await frame.evaluate(() => [scrollY, window.slow]).then(String), "2000,true")
    } finally {
      srv.close()
      await own.close()
    }
  })
  test("a plan's questions become form fields, and the frame reports each named field with its question and answer", () =>
    withPlanPage(QUESTIONS, undefined, async ({ page, frame, last, errors, post }) => {
      await page.waitForFunction(() => window.forms.length > 0)
      const first = await last()
      assert.equal(first.iaFormUser, false)
      assert.equal(
        summary(first.iaForm).join("\n"),
        "db|Which database?|SQLite|false\npages|Which pages?|Docs|false\nsize|How big?||false\nnotes|Anything else?||false\nquestion-1|A question with no name or type||false\ncache|Keep the cache?||false\nowner|Owner|ivan|false",
      )
      const meta = await frame.evaluate(() => {
        const q = document.querySelector("ia-question[name=db]")
        return [
          q.hasAttribute("title"),
          q.querySelector(".ia-ask").textContent,
          q.querySelector(":scope > p").textContent,
          q.querySelector("label code").textContent,
        ]
      })
      assert.deepEqual(meta, [false, "Which database?", "We have to pick one.", "16"])
      await frame.getByLabel("Postgres").check()
      await frame.locator("input.ia-other").fill("Blog")
      await frame.locator("select[name=size]").selectOption("l")
      await frame.locator("textarea[name=notes]").fill("one\ntwo")
      await frame.locator("input[name=cache]").check()
      await frame.locator("input[name=owner]").press("Enter")
      await page.waitForFunction(() => window.forms.at(-1).iaForm.find((f) => f.name === "cache").touched)
      const now = await last()
      assert.equal(now.iaFormUser, true)
      assert.equal(
        summary(now.iaForm).join("\n"),
        "db|Which database?|Postgres 16|true\npages|Which pages?|Docs|Something else: Blog|true\nsize|How big?|Large|true\nnotes|Anything else?|one\ntwo|true\nquestion-1|A question with no name or type||false\ncache|Keep the cache?|yes|true\nowner|Owner|ivan|false",
      )
      assert.deepEqual(now.iaForm[1].value, { v: ["docs", "\u0000other"], o: "Blog" })
      assert.ok(await frame.evaluate(() => !!document.querySelector("ia-question[name=db]")))
      assert.deepEqual(now.iaForm[0].initial, { value: { v: ["sqlite"] }, answer: ["SQLite"] })
      assert.deepEqual(now.iaForm[1].initial, { value: { v: ["docs"] }, answer: ["Docs"] })
      await post({ iaFormSent: ["db", "pages", "size", "cache"] })
      await frame.locator("input[name=owner]").fill("someone")
      await page.waitForFunction(() => window.forms.at(-1).iaForm.find((f) => f.name === "owner").touched)
      assert.deepEqual(
        (await last()).iaForm.filter((f) => f.touched).map((f) => f.name),
        ["notes", "owner"],
      )
      await post({ iaFormReset: true })
      await page.waitForFunction(() => window.forms.at(-1).iaFormUser === false)
      assert.deepEqual(summary((await last()).iaForm), summary(first.iaForm))
      assert.deepEqual(errors, [])
    }))
  test("a plan's unsent answers are put back in when it loads, and an earlier version's fields can't be changed", async () => {
    const answers = { db: { v: ["pg"] }, pages: { v: ["home", "\u0000other"], o: "</script><b>x</b>" }, notes: { v: ["</script>"] }, gone: { v: ["x"] } }
    await withPlanPage(QUESTIONS, { answers, key: "3" }, async ({ page, frame, last, errors }) => {
      await page.waitForFunction(() => window.forms.length > 0)
      const data = await last()
      assert.equal(data.iaFormKey, "3")
      const by = Object.fromEntries(data.iaForm.map((f) => [f.name, f]))
      assert.deepEqual([by.db.answer, by.pages.answer, by.notes.answer], [["Postgres 16"], ["Home", "Something else: </script><b>x</b>"], ["</script>"]])
      assert.deepEqual([by.db.touched, by.pages.touched, by.size.touched], [true, true, false])
      assert.equal(await frame.locator("input.ia-other").inputValue(), "</script><b>x</b>")
      assert.deepEqual(errors, [])
    })
    await withPlanPage(QUESTIONS, { readOnly: true }, async ({ page, frame, last }) => {
      await page.waitForFunction(() => window.forms.length > 0)
      assert.equal((await last()).iaFormKey, null)
      assert.ok(await frame.evaluate(() => [...document.querySelectorAll("input, select, textarea")].every((c) => c.disabled)))
    })
  })
})
