// HE-140 (apps/web's WindowControls.tsx and `.drag`): the page in the desktop app's window, which has no title bar.
// rust/web's window.rs asks where the window's buttons are (Electron's window controls overlay) and gives the boxes the
// window can be moved by, which are put in the page as `app-region: drag` elements: the canvas under them has no regions
// of its own. They only tell the window system where the bars are: what is on a bar (a button) isn't in a box, so its
// clicks come to the canvas as ever.

const overlayOf = () => {
  const o = navigator.windowControlsOverlay
  return typeof o === "object" && o !== null ? o : null
}

/** Whether the page is the desktop app's, whose top bars move its window (with its buttons over the page or not). */
export function window_in_app() {
  const bridge = window.huntawayDesktop
  return (typeof bridge === "object" && bridge !== null) || overlayOf()?.visible === true
}

/** Whether the desktop app opens another window on a page of the board (`openWindow`, HA-298). */
export function window_opens() {
  return typeof window.huntawayDesktop?.openWindow === "function"
}

/** Opens one on the page at `path`. */
export function window_open(path) {
  void window.huntawayDesktop.openWindow(path)
}

/** The title bar area, which the window's buttons leave: `[x, width, height, the page's width]`, or nothing with none. */
export function window_area() {
  const o = overlayOf()
  if (o?.visible !== true) return []
  const r = o.getTitlebarAreaRect()
  return r instanceof DOMRectReadOnly ? [r.x, r.width, r.height, window.innerWidth] : []
}

/** Calls `changed` when the buttons' place does. */
export function window_follow(changed) {
  const o = overlayOf()
  if (o instanceof EventTarget) o.addEventListener("geometrychange", () => changed())
  window.addEventListener("resize", () => {
    if (window_in_app()) changed()
  })
}

let layer = null
let last = ""

/** The boxes the window can be moved by: `[x, y, width, height]` of each, one after another. */
export function window_areas(boxes) {
  const key = boxes.join()
  if (key === last) return
  last = key
  if (layer === null) {
    layer = document.createElement("div")
    layer.id = "huntaway-window-drag"
    layer.setAttribute("aria-hidden", "true")
    layer.style.cssText = "position:fixed;left:0;top:0;width:0;height:0;pointer-events:none"
    document.body.append(layer)
  }
  const n = boxes.length / 4
  while (layer.childElementCount > n) layer.lastElementChild.remove()
  while (layer.childElementCount < n) layer.append(document.createElement("div"))
  for (let i = 0; i < n; i++) {
    const [x, y, w, h] = boxes.slice(i * 4, i * 4 + 4)
    const el = layer.children[i]
    el.style.cssText = `position:absolute;left:${x}px;top:${y}px;width:${w}px;height:${h}px;-webkit-app-region:drag`
  }
}
