import { assert, describe, it } from "@effect/vitest"
import { isTiling, titleBarOptions } from "./titleBar.ts"

describe("titleBar", () => {
  it("knows a tiling desktop from XDG_CURRENT_DESKTOP's list", () => {
    for (const wm of ["Hyprland", "sway", "ubuntu:niri"]) assert.isTrue(isTiling(wm))
    for (const wm of ["ubuntu:GNOME", "KDE", "", null]) assert.isFalse(isTiling(wm))
  })

  it("hides the title bar everywhere, with buttons except on a tiling desktop", () => {
    assert.deepStrictEqual(titleBarOptions("linux", "Hyprland"), { titleBarStyle: "hidden" })
    const gnome = titleBarOptions("linux", "GNOME")
    assert.strictEqual(gnome.titleBarStyle, "hidden")
    assert.deepInclude(gnome.titleBarOverlay, { height: 48 })
    assert.deepInclude(titleBarOptions("win32", null).titleBarOverlay, { height: 48 })
    assert.isObject(titleBarOptions("win32", "Hyprland").titleBarOverlay)
    const mac = titleBarOptions("darwin", null)
    assert.strictEqual(mac.titleBarStyle, "hidden")
    assert.isTrue(mac.titleBarOverlay)
  })
})
