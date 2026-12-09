// Writes status-<status>-<size>.svg: the column status icons as the web UI draws them (apps/web/src/components/ui/status.tsx,
// StatusIcon), in black: GPUI draws an SVG as a mask in the element's text colour. Run from this folder:
// `node gen-status.mjs`.
import fs from "node:fs"

const FRAC = { todo: 0, in_progress: 0.5, needs_attention: 0.5, in_review: 0.75, ready_for_merge: 1, done: 1, backlog: 0 }

for (const size of [11, 12, 13, 14]) {
  for (const status of Object.keys(FRAC)) {
    const r = size / 2 - 1.25
    const cx = size / 2
    const circ = 2 * Math.PI * (r - 2)
    const dash = status === "todo" ? ' stroke-dasharray="2 2"' : status === "backlog" ? ' stroke-dasharray="1 2.5"' : ""
    let inner = ""
    if (status === "needs_attention") {
      // The web UI's "!" is text in the page's bold sans at size * 0.62 on a baseline at cx + 3: drawn as its shape.
      const fs = size * 0.62
      const base = cx + 3
      const w = fs * 0.16
      inner =
        `<path d="M${cx - w / 2} ${base - fs * 0.72}h${w}l-${w * 0.15} ${fs * 0.5}h-${w * 0.7}z"/>` +
        `<rect x="${cx - w / 2}" y="${base - fs * 0.16}" width="${w}" height="${fs * 0.16}"/>`
    } else if (status === "done") {
      inner = `<path d="M${size * 0.3} ${cx} l${size * 0.14} ${size * 0.14} l${size * 0.26} -${size * 0.28}" fill="none" stroke="#000" stroke-width="1.6" stroke-linecap="round"/>`
    } else if (FRAC[status] > 0) {
      inner = `<circle cx="${cx}" cy="${cx}" r="${(r - 2) / 2}" fill="none" stroke="#000" stroke-width="${r - 2}" stroke-dasharray="${(circ / 2) * FRAC[status]} ${circ}" transform="rotate(-90 ${cx} ${cx})"/>`
    }
    const svg =
      `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${size} ${size}">` +
      `<circle cx="${cx}" cy="${cx}" r="${r}" fill="none" stroke="#000" stroke-width="1.5"${dash}/>${inner}</svg>\n`
    fs.writeFileSync(`status-${status}-${size}.svg`, svg)
  }
}
