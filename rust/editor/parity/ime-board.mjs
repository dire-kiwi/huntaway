// An input method's composition on the GPUI board (HE-141): a click on a text field gives the keyboard to the field's
// accessibility mirror (an <input> or <textarea> over it), and what an input method composes there must reach GPUI's
// field as marked text, committed at its end, as it does through gpui_web's own IME textarea (ime.mjs). Through
// Chromium's own IME events (CDP's Input.imeSetComposition and Input.insertText) on a test server with the GPUI build:
//
//   scripts/test-server.sh --seed --fake-claude --no-agents --ui-dir rust/web/dist > $TMPDIR/ime-env
//   node rust/editor/parity/ime-board.mjs --env $TMPDIR/ime-env [--out <dir>]     (default $TMPDIR/board-ime)
//
// The new task dialog's description (1-dialog-composing.png, 2-dialog-committed.png) and a task's composer
// (3-composer-composing.png, 4-composer-committed.png): each composing step's text is drawn underlined, and the field
// holds what was committed, once. It fails if a field's text isn't what was typed and committed.
import assert from "node:assert/strict"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { open, readEnv } from "../../../scripts/ui-check.mjs"

const args = process.argv.slice(2)
const opt = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined)
const where = opt("--env") ?? process.env.HUNTAWAY_TEST_ENV
const { url, token } = readEnv(where)
// The seeded project (test-server.sh --seed's HUNTAWAY_TEST_PROJECT).
const envFile = fs.statSync(where).isDirectory() ? path.join(where, "env") : where
const project = /HUNTAWAY_TEST_PROJECT=['"]?([^'"\s]+)/.exec(fs.readFileSync(envFile, "utf8"))?.[1]
assert.ok(project, "no HUNTAWAY_TEST_PROJECT: start the server with --seed")
const out = opt("--out") ?? path.join(process.env.TMPDIR || os.tmpdir(), "board-ime")
fs.mkdirSync(out, { recursive: true })

const ui = await open({ url, token, ui: "gpui", size: "1400x900" })
const { page } = ui
const cdp = await page.context().newCDPSession(page)
// The field that has the keyboard: a mirror's, as a click on a GPUI field leaves it.
const field = () =>
  page.evaluate(() => {
    const a = document.activeElement
    return a?.closest?.("#huntaway-a11y") ? { tag: a.tagName.toLowerCase(), value: a.value, label: a.getAttribute("aria-label") } : null
  })
const shot = async (name) => {
  await page.waitForTimeout(300)
  await page.screenshot({ path: path.join(out, name) })
  console.log(`${name}: ${JSON.stringify(await field())}`)
}
const compose = async (prefix, steps, commit, name) => {
  for (const text of steps) await cdp.send("Input.imeSetComposition", { text, selectionStart: text.length, selectionEnd: text.length })
  assert.equal((await field())?.value, `${prefix}${steps.at(-1)}`)
  await shot(`${name}-composing.png`)
  await cdp.send("Input.insertText", { text: commit })
  assert.equal((await field())?.value, `${prefix}${commit}`)
}
try {
  await ui.run([`goto /p/${project}`, "click New task", "wait Reads as"])
  await page.waitForFunction(() => document.activeElement?.closest?.("#huntaway-a11y"))
  await page.keyboard.type("Ask ")
  await compose("Ask ", ["n", "に", "にほ", "にほん"], "日本", "1-dialog")
  await page.keyboard.type(" later")
  await shot("2-dialog-committed.png")
  // GPUI's field has it, once: the dialog's "Reads as" row is drawn from the field's own text.
  assert.equal((await field())?.value, "Ask 日本 later")
  await ui.run(["press Control+Enter", "gone Reads as", "wait css=[data-task]"])

  // Its composer (a task not started yet: "Add extra instructions…").
  await ui.run(["click css=[data-task]", "click css=#huntaway-a11y textarea[placeholder^='Add extra instructions']"])
  await page.waitForFunction(() => document.activeElement?.closest?.("#huntaway-a11y"))
  await compose("", ["z", "zh", "中"], "中文", "3-composer")
  await page.keyboard.type(" ok")
  await shot("4-composer-committed.png")
  assert.equal((await field())?.value, "中文 ok")
  console.log("ok")
} finally {
  await ui.close()
}
