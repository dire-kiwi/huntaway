import type { BrowserWindowConstructorOptions } from "electron"

// The board's windows have no title bar (HE-140): the board's top bars drag the window (their `drag` class). macOS keeps
// its traffic lights, over the sidebar's top bar; Windows and Linux get Electron's window controls overlay, over the
// right of the page's top bar, where the board leaves room for them (WindowControlsSpace). A tiling desktop gets no
// buttons: it places, sizes and closes windows itself.

/** The height of the board's top bars (h-12): the buttons are centred in it. */
const TOP_BAR = 48

/** `XDG_CURRENT_DESKTOP`'s names (lower-cased) for desktops that tile their windows. */
const TILING = new Set(["hyprland", "sway", "niri", "i3", "river", "qtile", "bspwm", "awesome", "dwm", "xmonad", "herbstluftwm", "leftwm", "miracle-wm"])

/** Whether `desktopEnv` (`XDG_CURRENT_DESKTOP`, a `:`-separated list) names a tiling desktop. */
export const isTiling = (desktopEnv: string | null): boolean => (desktopEnv ?? "").split(":").some((name) => TILING.has(name.trim().toLowerCase()))

/** A board window's title bar options, on `platform` under `desktopEnv`. */
export const titleBarOptions = (
  platform: string,
  desktopEnv: string | null,
): Pick<BrowserWindowConstructorOptions, "titleBarStyle" | "titleBarOverlay" | "trafficLightPosition"> => {
  if (platform === "darwin") return { titleBarStyle: "hidden", titleBarOverlay: true, trafficLightPosition: { x: 16, y: 17 } }
  if (platform === "linux" && isTiling(desktopEnv)) return { titleBarStyle: "hidden" }
  // The stock theme's background and muted text: the top bars are on the page's background.
  return { titleBarStyle: "hidden", titleBarOverlay: { color: "#0b0b0e", symbolColor: "#9a9aab", height: TOP_BAR } }
}

/**
 * A strip over the top of the app's own pages (the progress and error pages) that drags the window, as the board's top
 * bars do.
 */
export const DRAG_STRIP = `<div style="position:fixed;inset:0 0 auto;height:${TOP_BAR}px;-webkit-app-region:drag"></div>`
