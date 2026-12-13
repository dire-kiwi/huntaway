export interface Point {
  x: number
  y: number
}

export interface Rect {
  left: number
  top: number
  right: number
  bottom: number
}

export function pointInPolygon(p: Point, poly: Point[]) {
  let inside = false
  for (let i = 0, j = poly.length - 1; i < poly.length; j = i++) {
    const a = poly[i]
    const b = poly[j]
    if (a && b && a.y > p.y !== b.y > p.y && p.x < ((b.x - a.x) * (p.y - a.y)) / (b.y - a.y) + a.x) inside = !inside
  }
  return inside
}

const inRect = (p: Point, r: Rect) => p.x >= r.left && p.x <= r.right && p.y >= r.top && p.y <= r.bottom
const cross = (o: Point, a: Point, b: Point) => (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
const crosses = (a: Point, b: Point, c: Point, d: Point) => cross(c, d, a) * cross(c, d, b) < 0 && cross(a, b, c) * cross(a, b, d) < 0

export function polygonHitsRect(poly: Point[], rect: Rect) {
  if (!poly.length) return false
  if (poly.length < 3) return poly.some((p) => inRect(p, rect))
  if (pointInPolygon({ x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 }, poly)) return true
  const corners: Point[] = [
    { x: rect.left, y: rect.top },
    { x: rect.right, y: rect.top },
    { x: rect.right, y: rect.bottom },
    { x: rect.left, y: rect.bottom },
  ]
  for (let i = 0; i < poly.length - 1; i++) {
    const a = poly[i]
    const b = poly[i + 1]
    if (!a || !b) continue
    if (inRect(a, rect) || inRect(b, rect) || corners.some((c, k) => crosses(a, b, c, corners[(k + 1) % 4] ?? c))) return true
  }
  return false
}

export function reach(path: Point[]) {
  const [first] = path
  return first ? Math.max(0, ...path.map((p) => Math.hypot(p.x - first.x, p.y - first.y))) : 0
}

export function clipped(rect: Rect, clip: Rect): Rect | null {
  const r = {
    left: Math.max(rect.left, clip.left),
    top: Math.max(rect.top, clip.top),
    right: Math.min(rect.right, clip.right),
    bottom: Math.min(rect.bottom, clip.bottom),
  }
  return r.left < r.right && r.top < r.bottom ? r : null
}
