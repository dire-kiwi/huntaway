import type { BrowserWindowConstructorOptions } from "electron"

const TOP_BAR = 48
const TILING = new Set(["hyprland", "sway", "niri", "i3", "river", "qtile", "bspwm", "awesome", "dwm", "xmonad", "herbstluftwm", "leftwm", "miracle-wm"])

export const isTiling = (desktopEnv: string | null): boolean => (desktopEnv ?? "").split(":").some((name) => TILING.has(name.trim().toLowerCase()))

export const titleBarOptions = (
  platform: string,
  desktopEnv: string | null,
): Pick<BrowserWindowConstructorOptions, "titleBarStyle" | "titleBarOverlay" | "trafficLightPosition"> =>
  platform === "darwin"
    ? { titleBarStyle: "hidden", titleBarOverlay: true, trafficLightPosition: { x: 16, y: 17 } }
    : platform === "linux" && isTiling(desktopEnv)
      ? { titleBarStyle: "hidden" }
      : { titleBarStyle: "hidden", titleBarOverlay: { color: "#0b0b0e", symbolColor: "#9a9aab", height: TOP_BAR } }

export const DRAG_STRIP = `<div style="position:fixed;inset:0 0 auto;height:${TOP_BAR}px;-webkit-app-region:drag"></div>`
