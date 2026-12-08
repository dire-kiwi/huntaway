import { assert, describe, it } from "@effect/vitest"
import { isTiling, titleBarOptions } from "./titleBar.ts"

describe("titleBar", () => {
  it("knows a tiling desktop from XDG_CURRENT_DESKTOP's list", () => {
    assert.isTrue(isTiling("Hyprland"))
    assert.isTrue(isTiling("sway"))
    assert.isTrue(isTiling("ubuntu:niri"))
    assert.isFalse(isTiling("ubuntu:GNOME"))
    assert.isFalse(isTiling("KDE"))
    assert.isFalse(isTiling(""))
    assert.isFalse(isTiling(null))
  })

  it("hides the title bar everywhere, with buttons except on a tiling desktop", () => {
    assert.deepStrictEqual(titleBarOptions("linux", "Hyprland"), { titleBarStyle: "hidden" })
    const gnome = titleBarOptions("linux", "GNOME")
    assert.strictEqual(gnome.titleBarStyle, "hidden")
    assert.deepInclude(gnome.titleBarOverlay, { height: 48 })
    assert.deepInclude(titleBarOptions("win32", null).titleBarOverlay, { height: 48 })
    // A tiling desktop's name means nothing off Linux.
    assert.isObject(titleBarOptions("win32", "Hyprland").titleBarOverlay)
    const mac = titleBarOptions("darwin", null)
    assert.strictEqual(mac.titleBarStyle, "hidden")
    assert.isTrue(mac.titleBarOverlay)
  })
})
