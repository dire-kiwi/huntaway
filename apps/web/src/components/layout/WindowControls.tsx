import { clsx } from "clsx"
import { useSyncExternalStore } from "react"

// HE-140: the desktop app's windows have no title bar; the top bars (their `drag` class) move the window. Its buttons
// (Electron's window controls overlay) sit over the top of the page: on the left on macOS, over the sidebar's top bar,
// and on the right on Windows and Linux, over the page's. Those top bars keep room for them with a WindowControlsSpace.
// In a browser, in full screen, or on a tiling desktop (no buttons) there are none, and it takes no room.

/** The window's controls overlay (`navigator.windowControlsOverlay`), when there is one showing. */
const overlay = (): { readonly rect: DOMRectReadOnly } | null => {
  const wco: unknown = Reflect.get(navigator, "windowControlsOverlay")
  if (typeof wco !== "object" || wco === null || Reflect.get(wco, "visible") !== true) return null
  const rect: unknown = Reflect.apply(Reflect.get(wco, "getTitlebarAreaRect"), wco, [])
  return rect instanceof DOMRectReadOnly ? { rect } : null
}

/** How wide the window's buttons are on `side` of the top of the page, in CSS pixels: 0 with none there. */
const inset = (side: "left" | "right"): number => {
  const shown = overlay()
  if (shown === null || shown.rect.width === 0) return 0
  return Math.max(0, Math.round(side === "left" ? shown.rect.x : window.innerWidth - shown.rect.x - shown.rect.width))
}

const subscribe = (changed: () => void) => {
  const wco: unknown = Reflect.get(navigator, "windowControlsOverlay")
  const target = wco instanceof EventTarget ? wco : null
  target?.addEventListener("geometrychange", changed)
  window.addEventListener("resize", changed)
  return () => {
    target?.removeEventListener("geometrychange", changed)
    window.removeEventListener("resize", changed)
  }
}

/**
 * Room for the window's buttons, at the `side` end of a top bar (a flex row). `className` takes back the bar's own
 * padding on that side (`-mr-5` in a `px-5` bar), so that its gap is all there is between the bar's content and them.
 */
export function WindowControlsSpace({ side, className }: { side: "left" | "right"; className?: string }) {
  const width = useSyncExternalStore(subscribe, () => inset(side))
  return width > 0 ? <span aria-hidden className={clsx("shrink-0 self-stretch", className)} style={{ width }} /> : null
}

/** A strip over the top of a page with no top bar of its own (the onboarding's), which moves the desktop app's window. */
export const DragStrip = () => <div aria-hidden className="drag pointer-events-none fixed inset-x-0 top-0 h-12" />
