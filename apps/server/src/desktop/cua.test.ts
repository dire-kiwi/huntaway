import { assert, describe, it } from "@effect/vitest"
import { actSummary, newestFirst, sessionEnv, sessionKind, unsafeArchivePath } from "./cua.ts"

describe("cua helpers", () => {
  it("resolves driver session env and kind on Linux and macOS", () => {
    const systemd = "DISPLAY=:0\nWAYLAND_DISPLAY=wayland-1\nHOME=/elsewhere\nXDG_SESSION_TYPE=wayland\nbroken"
    assert.deepStrictEqual(sessionEnv({ XDG_SESSION_TYPE: "x11" }, true, systemd, []), {
      DISPLAY: ":0",
      WAYLAND_DISPLAY: "wayland-1",
      XDG_SESSION_TYPE: "x11",
      CUA_DRIVER_RS_ENABLE_WAYLAND: "1",
    })
    assert.deepStrictEqual(sessionEnv({}, true, "", ["bus", "wayland-0.lock", "wayland-0"]), {
      WAYLAND_DISPLAY: "wayland-0",
      CUA_DRIVER_RS_ENABLE_WAYLAND: "1",
    })
    assert.deepStrictEqual(sessionEnv({ DISPLAY: ":1" }, true, "WAYLAND_DISPLAY=wayland-1", []), { DISPLAY: ":1" })
    assert.deepStrictEqual(sessionEnv({}, false, "DISPLAY=:0", ["wayland-0"]), {})
    assert.deepStrictEqual(
      [sessionKind({ WAYLAND_DISPLAY: "w" }, "linux"), sessionKind({ DISPLAY: ":0" }, "linux"), sessionKind({}, "linux"), sessionKind({}, "darwin")],
      ["wayland", "x11", null, "macos"],
    )
  })

  it("summarizes actions and validates archive paths / version order", () => {
    assert.strictEqual(
      actSummary([
        { tool: "type_text", args: { text: "hi" } },
        { tool: "press_key", args: { key: "return" } },
      ]),
      'type "hi", press return',
    )
    assert.strictEqual(
      actSummary([
        { tool: "hotkey", args: { keys: ["ctrl", "s"] } },
        { tool: "set_value", args: { value: 3 } },
      ]),
      'press ctrl+s, set "3"',
    )
    assert.strictEqual(
      actSummary([{ tool: "click" }, { tool: "double_click" }, { tool: "scroll" }, { tool: "drag" }, { tool: "move_cursor" }]),
      "click, double click, scroll, drag, … (5 steps)",
    )
    assert.strictEqual(actSummary([]), "no steps")
    assert.deepStrictEqual(["./\n./cua-driver\n./lib/x.so", "./cua-driver\n../evil", "/etc/passwd"].map(unsafeArchivePath), [
      undefined,
      "../evil",
      "/etc/passwd",
    ])
    assert.deepStrictEqual(newestFirst(["0.9.0", "0.10.1", "0.10.0"]), ["0.10.1", "0.10.0", "0.9.0"])
  })
})
