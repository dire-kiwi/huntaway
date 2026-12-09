// HE-140: the desktop app's windows have no title bar. Its buttons (Electron's window controls overlay, which a stand-in
// gives here) sit over the top of the page, whose top bars keep room for them and move the window, but not where a
// control is, or a dialog is over them. The window system takes the press before the page where the page's
// `app-region`s say the window can be moved, so the checks read those as Chromium does: in the page's order, each
// `drag` box added and each `no-drag` one taken away.
import assert from "node:assert/strict"
import { afterAll, beforeAll, test } from "vite-plus/test"
import { eventually, seedBoard, startServer, UI, withBrowser } from "./harness.mjs"

let server, board, task
beforeAll(async () => {
  server = startServer()
  board = await seedBoard(server, [{ title: "First of two", fanout_id: "fan" }, { title: "Second of two", fanout_id: "fan" }, { title: "Read the docs" }])
  task = board.tasks[2]
})
afterAll(() => server?.stop())

/** Electron's overlay with buttons `left` and `right` wide on the page, 48 high, and the app's bridge. */
const desktopWindow = ({ left, right }) => {
  if (window !== window.top) return
  window.huntawayDesktop = {}
  if (left + right === 0) return
  const overlay = Object.assign(new EventTarget(), {
    visible: true,
    getTitlebarAreaRect: () => (overlay.visible ? new DOMRect(left, 0, innerWidth - left - right, 48) : new DOMRect()),
  })
  Object.defineProperty(navigator, "windowControlsOverlay", { value: overlay, configurable: true })
}
const LINUX = { left: 0, right: 96 }
const MAC = { left: 86, right: 0 }
const TILING = { left: 0, right: 0 }
const WIDTH = 1440

/** Whether the window can be moved by each of `points`. */
const moves = (page, points) =>
  page.evaluate((ps) => {
    const on = ps.map(() => false)
    for (const el of document.querySelectorAll("body *")) {
      const region = getComputedStyle(el).getPropertyValue("-webkit-app-region")
      if (region !== "drag" && region !== "no-drag") continue
      const r = el.getBoundingClientRect()
      for (const [i, [x, y]] of ps.entries()) if (x >= r.left && x < r.right && y >= r.top && y < r.bottom) on[i] = region === "drag"
    }
    return on
  }, points)
const middle = (b) => [b.x + b.width / 2, b.y + b.height / 2]
const box = async (locator) => {
  await locator.waitFor()
  return locator.boundingBox()
}

const inWindow = (buttons, fn, opts = {}) =>
  withBrowser(server, { size: `${WIDTH}x900`, ...opts }, async (ui) => {
    if (buttons) await ui.context.addInitScript(desktopWindow, buttons)
    await fn(ui)
  })

test("the board's top bar keeps room for the buttons on the right, and moves the window but for its controls", async () => {
  await inWindow(LINUX, async (ui) => {
    await ui.run([`goto /p/${board.project.id}`, "wait Read the docs"])
    const add = ui.page.getByRole("button", { name: "New task", exact: true })
    await eventually(async () => {
      const b = await box(add)
      // The bar's gap (12) is all there is between its last control and the window's.
      assert.equal(Math.round(b.x + b.width), WIDTH - LINUX.right - 12)
    })
    const b = await box(add)
    const settings = await box(ui.page.locator(`button[title="Project settings"]`))
    await eventually(async () =>
      assert.deepEqual(await moves(ui.page, [[300, 24], [20, 40], middle(b), middle(settings), [700, 200], [120, 200]]), [
        true,
        true,
        false,
        false,
        false,
        false,
      ]),
    )
    // Its controls are pressed as ever, and a dialog over the bar takes it.
    await ui.run(["click New task", "wait [role=dialog]"])
    await eventually(async () =>
      assert.deepEqual(
        await moves(ui.page, [
          [300, 24],
          [20, 40],
        ]),
        [false, false],
      ),
    )
    await ui.run(["press Escape", "gone [role=dialog]"])
    await eventually(async () => assert.deepEqual(await moves(ui.page, [[300, 24]]), [true]))
  })
})

test("on macOS the sidebar's top bar keeps room for the traffic lights, and the page's none", async () => {
  await inWindow(MAC, async (ui) => {
    await ui.run([`goto /p/${board.project.id}`, "wait Read the docs"])
    await eventually(async () => {
      // The room, the bar's gap, the logo and the gap again.
      assert.equal(Math.round((await box(ui.page.locator("aside").getByText("Huntaway", { exact: true }).first())).x), MAC.left + 8 + 20 + 8)
      const b = await box(ui.page.getByRole("button", { name: "New task", exact: true }))
      assert.equal(Math.round(b.x + b.width), WIDTH - 20)
    })
  })
})

test("the buttons' room goes with them, as in full screen", async () => {
  await inWindow(LINUX, async (ui) => {
    await ui.run([`goto /p/${board.project.id}`, "wait Read the docs"])
    const right = async () => {
      const b = await box(ui.page.getByRole("button", { name: "New task", exact: true }))
      return WIDTH - Math.round(b.x + b.width)
    }
    await eventually(async () => assert.equal(await right(), 108))
    const show = (visible) =>
      ui.page.evaluate((v) => {
        navigator.windowControlsOverlay.visible = v
        navigator.windowControlsOverlay.dispatchEvent(new Event("geometrychange"))
      }, visible)
    await show(false)
    await eventually(async () => assert.equal(await right(), 20))
    await show(true)
    await eventually(async () => assert.equal(await right(), 108))
  })
})

test("a tiling desktop's window has no buttons: its bars move it and keep no room", async () => {
  await inWindow(TILING, async (ui) => {
    await ui.run([`goto /p/${board.project.id}`, "wait Read the docs"])
    const b = await box(ui.page.getByRole("button", { name: "New task", exact: true }))
    assert.equal(Math.round(b.x + b.width), WIDTH - 20)
    await eventually(async () => assert.deepEqual(await moves(ui.page, [[300, 24], middle(b)]), [true, false]))
  })
})

test("in a browser nothing is any different", async () => {
  await inWindow(null, async (ui) => {
    await ui.run([`goto /p/${board.project.id}`, "wait Read the docs"])
    const b = await box(ui.page.getByRole("button", { name: "New task", exact: true }))
    assert.equal(Math.round(b.x + b.width), WIDTH - 20)
    // The React page's regions are its stylesheet's, which a browser ignores; the GPUI page makes no elements for them.
    if (UI === "gpui") assert.equal(await ui.page.locator("#huntaway-window-drag").count(), 0)
  })
})

test("every page's top bar moves the window, with its controls clear of the buttons", async () => {
  const { host_id } = await (await fetch(`${server.url}/api/health`)).json()
  await inWindow(LINUX, async (ui) => {
    for (const [path, shown] of [
      ["/profile/Default", "Read the docs"],
      ["/settings", "Settings"],
      [`/p/${board.project.id}/settings`, "Settings"],
      [`/p/${board.project.id}/images`, "Images"],
      [`/hosts/${host_id}`, "Settings"],
      ["/analytics", "Analytics"],
      ["/guide", "On GitHub"],
      ["/assistant/Default", "assistant"],
    ]) {
      await ui.run([`goto ${path}`, `wait ${shown}`])
      await eventually(async () => {
        const controls = await ui.page.locator("button, a, input, [role=combobox]").evaluateAll((all) =>
          all
            .map((el) => el.getBoundingClientRect())
            .filter((r) => r.width > 0 && r.height > 0 && r.top >= 0 && r.bottom <= 48 && r.left >= 240)
            .map((r) => [r.left, r.top, r.right, r.bottom]),
        )
        for (const [, , right] of controls) assert.ok(right <= WIDTH - LINUX.right, `${path}: a control ends at ${right}, under the window's buttons`)
        const free = [WIDTH - LINUX.right + 10, 3]
        const points = [free, ...controls.map(([l, t, r, b]) => [(l + r) / 2, (t + b) / 2])]
        assert.deepEqual(await moves(ui.page, points), [true, ...controls.map(() => false)], path)
      })
    }
  })
})

test("a page's link back to the board, on its bar, is still pressed", async () => {
  await inWindow(LINUX, async (ui) => {
    await ui.run([`goto /p/${board.project.id}/settings`, "wait Settings"])
    // Text rather than a control to the GPUI page's accessibility tree.
    const link = ui.page.getByText(board.project.name, { exact: true }).filter({ visible: true })
    await eventually(async () => {
      const all = await Promise.all((await link.all()).map((l) => l.boundingBox()))
      const at = all.find((b) => b && b.x >= 240 && b.y < 48)
      assert.ok(at, "the link is on the bar")
      assert.deepEqual(await moves(ui.page, [middle(at), [700, 24]]), [false, true])
    })
  })
})

test("the compare view's bar is the window's on both sides, over the board's", async () => {
  for (const buttons of [LINUX, MAC])
    await inWindow(buttons, async (ui) => {
      await ui.run([`goto /p/${board.project.id}?task=${board.tasks[0].id}&compare`, "wait [data-compare] >> text=Compare 2 tasks from one prompt"])
      await eventually(async () => {
        const close = await box(ui.page.locator(`[data-compare] button[title="Close (Esc)"]`).first())
        assert.equal(Math.round(close.x + close.width), WIDTH - (buttons.right ? buttons.right + 8 : 16))
        const title = await box(ui.page.locator("[data-compare]").getByText("Compare 2 tasks from one prompt").first())
        assert.equal(Math.round(title.x), (buttons.left ? buttons.left + 8 : 16) + 15 + 8)
        // [700, 22] is over the board's own controls, under the view.
        assert.deepEqual(await moves(ui.page, [[800, 4], [700, 22], middle(close), [800, 300]]), [true, true, false, false])
      })
      await ui.run([`click css=[data-compare] button[title="Close (Esc)"]`, "gone [data-compare]"])
    })
})

test("a task as a dialog is under the buttons, and its backdrop doesn't move the window", async () => {
  await inWindow(LINUX, async (ui) => {
    // `env(titlebar-area-height)` is Electron's to give: the React page's stylesheet has the overlay's 48 px in its place.
    await ui.context.route(/\.css$/, async (route) => {
      const answer = await route.fetch()
      await route.fulfill({ response: answer, body: (await answer.text()).replaceAll(/env\(titlebar-area-height,\s*0(px)?\)/g, "48px") })
    })
    await ui.run([`goto /p/${board.project.id}?task=${task.id}`, `wait [title="Collapse into the side panel"]`])
    await eventually(async () => {
      const panel = await box(ui.page.locator(".fixed.inset-3").first())
      assert.equal(Math.round(panel.y), 48)
      assert.equal(Math.round(panel.y + panel.height), 900 - 32)
      assert.deepEqual(
        await moves(ui.page, [
          [300, 24],
          [20, 40],
        ]),
        [false, false],
      )
    })
  })
})

test("the token screen has a strip that moves the window", async () => {
  await inWindow(
    LINUX,
    async (ui) => {
      await ui.run(["goto /", "wait Access token required"])
      await eventually(async () =>
        assert.deepEqual(
          await moves(ui.page, [
            [700, 24],
            [700, 450],
          ]),
          [true, false],
        ),
      )
    },
    { token: "", allowErrors: [/401|token|Unauthorized/i] },
  )
})
