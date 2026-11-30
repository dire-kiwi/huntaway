// HE-141: what the TypeScript host keeps and sends as it is reads on the page as `JSON.parse` reads it. A string cut
// between the two halves of an emoji is stored as `JSON.stringify` writes it, with a lone surrogate escape
// (`"abc\ud83d"`), and a tool's result can nest deeper than serde_json's 128 levels; the GPUI page read each frame with
// serde_json, which turns both down, and failed every call in flight on the socket: the board stayed on "Loading the
// board…" while a task's todos had one, and a thread with one stayed empty while its subscriptions were sent again
// every second. Here the rows are written into the test server's database, as the TypeScript host leaves them.
import assert from "node:assert/strict"
import { DatabaseSync } from "node:sqlite"
import { join } from "node:path"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { seedBoard, seedThread, startServer, withBrowser } from "./harness.mjs"

const CUT = "Cut after abc\ud83d"
const DEPTH = 1000
/** An array nested `n` deep around a 1. */
const nested = (n) => (n === 0 ? 1 : [nested(n - 1)])

let server, board, task
beforeAll(async () => {
  server = startServer()
  board = await seedBoard(server, [{ title: "A task with cut text", status: "in_progress" }])
  task = board.tasks[0]
  const db = new DatabaseSync(join(server.dataDir, "board.db"))
  try {
    // The server writes to it too as it runs: wait for its lock rather than fail on it.
    db.exec("PRAGMA busy_timeout = 10000")
    db.prepare("UPDATE tasks SET todos = ? WHERE id = ?").run(
      JSON.stringify([
        { text: CUT, status: "in_progress" },
        { text: "Then the rest", status: "pending" },
      ]),
      task.id,
    )
  } finally {
    db.close()
  }
  seedThread(server, task, [
    { id: "legacy:1", type: "user_message", text: "Show what was cut." },
    { id: "legacy:2:0", type: "assistant_message", text: `The reply was cut: ${CUT}` },
    {
      id: "toolu_deep",
      type: "tool_call",
      name: "Bash",
      kind: "shell",
      // An input nested deeper than serde_json reads by default (its schema is `Unknown`: sent as it is), as deep as
      // the Rust host reads (huntaway_protocol::json_text's MAX_DEPTH, 1024).
      input: { command: "echo deep", tree: nested(DEPTH) },
      command: "echo deep",
      status: "completed",
      result: { content: "deep result" },
    },
    { id: "legacy:3:0", type: "assistant_message", text: "After the deep one." },
  ])
})
afterAll(() => server?.stop())

/** Text with each lone surrogate as U+FFFD, as the browser draws it (React's DOM keeps the surrogate itself). */
const drawn = (text) => text.toWellFormed()

test("a task whose todos have a cut emoji loads on the board, the todo shown with U+FFFD", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}`, "wait A task with cut text"])
    const list = page.locator("[data-task]", { hasText: "A task with cut text" }).locator("[aria-label='Todo list'] li")
    await list.nth(1).waitFor()
    const items = await list.evaluateAll((els) => els.map((el) => el.innerText.replace(/\s+/g, " ").trim()))
    assert.deepEqual(items.map(drawn), ["◐ Cut after abc�", "○ Then the rest"])
  })
})

test("a thread with a cut emoji and a deeply nested result shows its items", async () => {
  await withBrowser(server, {}, async (ui) => {
    const { page } = ui
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, "wait Show what was cut.", "wait After the deep one."])
    const reply = page.getByText("The reply was cut:", { exact: false }).first()
    assert.equal(drawn((await reply.innerText()).trim()), "The reply was cut: Cut after abc�")
    await page.getByText("echo deep").first().waitFor()
    // The board is still there beside it.
    await page.getByText("A task with cut text").first().waitFor()
  })
})
