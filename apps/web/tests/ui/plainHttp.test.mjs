// The board opened over plain HTTP on another machine's name (a LAN or Tailscale address), which isn't a secure page:
// the browser gives it no `navigator.clipboard`, so what copies goes through a hidden textarea (ui/links.tsx `copyText`,
// rust/web/src/copy.js). On the GPUI page a call of the missing one stopped the board.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { launch } from "../../../../scripts/ui-check.mjs"
import { eventually, makeTask, routeRpc, seedBoard, startServer, success, UI, withBrowser } from "./harness.mjs"

const NAME = "board.test"
let server, board, browser
beforeAll(async () => {
  server = startServer()
  board = await seedBoard(server)
  browser = await launch(undefined, { shell: true, ui: UI, args: [`--host-resolver-rules=MAP ${NAME} 127.0.0.1`] })
})
afterAll(async () => {
  await browser?.close()
  server?.stop()
})

/**
 * Runs `fn` on the board at NAME, with `copied(text)`: waits for `text` (or a match of it) on the clipboard, as a page of the same browser
 * that may read it does (the server's own address, which is a secure one).
 */
const onPlainHttp = (fn) =>
  withBrowser({ ...server, url: server.url.replace("127.0.0.1", NAME) }, { browser }, async (ui) => {
    const { page, context } = ui
    await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: server.url })
    const reader = await context.newPage()
    await reader.goto(`${server.url}/manifest.webmanifest`)
    await page.bringToFront()
    const copied = async (text) => {
      await reader.bringToFront()
      await eventually(async () => {
        const now = await reader.evaluate(() => navigator.clipboard.readText())
        if (typeof text === "string") assert.equal(now, text)
        else assert.match(now, text)
      })
      await reader.evaluate(() => navigator.clipboard.writeText("(nothing)"))
      await page.bringToFront()
    }
    await fn({ ...ui, copied })
  })

const insecure = (page) =>
  page.evaluate(() => {
    if (window.isSecureContext || navigator.clipboard) throw new Error("this page is a secure one")
  })

test("Copy buttons copy", async () => {
  const task = await makeTask(server, board.project, { title: "Has a worktree" })
  await onPlainHttp(async ({ run, page, copied }) => {
    await run(["goto /settings/network", "wait css=button:text-is('Copy')"])
    await insecure(page)
    await page.getByRole("button", { name: "Copy", exact: true }).click()
    await copied(new RegExp(`^http://.*/\\?token=${server.token}$`))

    await run([`goto /p/${board.project.id}?task=${task.id}`])
    const worktree = page.locator("section:has(h3:text-is('Worktree'))")
    await worktree.getByRole("button", { name: "Set up" }).click()
    await worktree.getByTitle("Copy path").click()
    const { worktree_path } = await server.rpc("tasks.get", { id: task.id })
    await copied(worktree_path)
  })
})

test("a field's copy and cut keys copy, and it goes on being typed in", async () => {
  await onPlainHttp(async ({ run, page, copied }) => {
    await run([`goto /p/${board.project.id}`, "click New task", "wait role=dialog"])
    await insecure(page)
    await page.getByRole("dialog").getByPlaceholder("Title").click()
    await page.keyboard.type("Copied from here")
    await page.keyboard.press("Control+a")
    await page.keyboard.press("Control+c")
    await copied("Copied from here")
    // The GPUI page leaves Ctrl+C in a field to the browser, and copies itself for these.
    await page.keyboard.press("Control+Insert")
    await copied("Copied from here")
    await page.keyboard.press("Shift+Delete")
    await copied("Copied from here")
    await page.keyboard.type("Typed after")
    await page.keyboard.press("Control+Enter")
    await run(["wait Typed after"])
  })
})

test("what's copied in a terminal (tmux's OSC 52) is copied, and the terminal goes on", async () => {
  const task = await makeTask(server, board.project, { title: "A terminal", status: "in_review" })
  await onPlainHttp(async ({ run, page, copied }) => {
    let socket
    const input = []
    await routeRpc(page, (request) => {
      if (request.tag === "terminal.status") return success({ available: true, running: true, cwd: "/test", reason: null, tool: null })
      if (request.tag === "terminal.open") return success({ ticket: "t1" })
      return undefined
    })
    let ready = false
    await page.routeWebSocket(/\/api\/terminal\//, (ws) => {
      socket = ws
      ws.onMessage((data) => {
        if (typeof data !== "string") input.push(data.toString())
        else if (JSON.parse(data).type === "resize" && !ready) {
          ready = true
          ws.send(Buffer.from("Terminal output ready\r\n$ "))
        }
      })
      ws.send(JSON.stringify({ type: "ready" }))
    })
    await run([`goto /t/${task.id}`, "click terminal"])
    await insecure(page)
    await page.getByText("Terminal output ready").first().waitFor({ timeout: 20000 })
    const keys = page.locator(".xterm-helper-textarea")
    // The browser lets a page copy just after the user did something in it.
    await keys.press("a")
    await eventually(() => assert.deepEqual(input, ["a"]))
    socket.send(Buffer.from(`\x1b]52;c;${Buffer.from("From tmux").toString("base64")}\x07`))
    await copied("From tmux")
    await keys.press("b")
    await eventually(() => assert.deepEqual(input, ["a", "b"]))
  })
})
