#!/usr/bin/env node
// Pictures for the generated images' screens (HE-148; images-seed.mjs, scripts/thread-seed.sh): drawn here, so no image
// model runs. A farm's hills under a sky, with a barn or a gate on them, in the sizes Antigravity makes, as a PNG.
//
//   node tests/parity/pictures.mjs barn 1024x1024   # its PNG in base64
import { pathToFileURL } from "node:url"
import { crc32, deflateSync } from "node:zlib"

const chunk = (type, data) => {
  const body = Buffer.concat([Buffer.from(type, "latin1"), data])
  const out = Buffer.alloc(body.length + 8)
  out.writeUInt32BE(data.length, 0)
  body.copy(out, 4)
  out.writeUInt32BE(crc32(body), body.length + 4)
  return out
}

/** A PNG of `width` by `height` whose pixel at (x, y), each 0 to 1, is `colour(x, y)`'s [r, g, b]. */
function png(width, height, colour) {
  const rows = Buffer.alloc(height * (1 + width * 3))
  for (let y = 0; y < height; y++)
    for (let x = 0; x < width; x++) rows.set(colour((x + 0.5) / width, (y + 0.5) / height), y * (1 + width * 3) + 1 + x * 3)
  const head = Buffer.alloc(13)
  head.writeUInt32BE(width, 0)
  head.writeUInt32BE(height, 4)
  head.set([8, 2, 0, 0, 0], 8)
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk("IHDR", head),
    chunk("IDAT", deflateSync(rows)),
    chunk("IEND", Buffer.alloc(0)),
  ])
}

const mix = (a, b, t) => a.map((v, i) => Math.round(v + (b[i] - v) * t))
const inside = (x, y, [left, top, right, bottom]) => x >= left && x < right && y >= top && y < bottom

/** The hills under a `sky` (its top and its foot), `on` them what's drawn there (null where it isn't). */
const farm = (sky, hills, on) => (x, y) => {
  const drawn = on(x, y)
  if (drawn) return drawn
  const near = 0.72 + 0.05 * Math.sin(x * 5)
  const far = 0.6 + 0.07 * Math.sin(x * 7 + 2)
  // Mown in stripes: what shimmers in a thumbnail sampled without its pixels' mean.
  if (y > near) return mix(hills, [0, 0, 0], Math.floor((x + y) * 90) % 2 ? 0.1 : 0.25)
  return y > far ? mix(hills, sky[1], 0.35) : mix(sky[0], sky[1], y / far)
}

const barn = (wall) => (x, y) => {
  if (inside(x, y, [0.45, 0.62, 0.55, 0.78])) return [60, 30, 24]
  if (inside(x, y, [0.34, 0.5, 0.66, 0.78])) return Math.floor(x * 120) % 4 ? wall : mix(wall, [0, 0, 0], 0.3)
  const roof = y > 0.34 && y < 0.5 && Math.abs(x - 0.5) < 0.2 * ((y - 0.34) / 0.16) + 0.02
  return roof ? [72, 72, 84] : null
}
const gate = (x, y) => {
  const bar = [0.56, 0.64, 0.72, 0.8].some((top) => inside(x, y, [0.22, top, 0.78, top + 0.025]))
  return bar || inside(x, y, [0.2, 0.52, 0.235, 0.88]) || inside(x, y, [0.765, 0.52, 0.8, 0.88]) ? [236, 226, 204] : null
}
const snow = (on) => (x, y) => (Math.hypot(((x * 23) % 1) - 0.5, ((y * 23 + Math.floor(x * 23) * 0.37) % 1) - 0.5) < 0.12 ? [250, 250, 255] : on(x, y))

const DAY = [
  [70, 130, 200],
  [196, 224, 240],
]
const DUSK = [
  [52, 36, 92],
  [240, 150, 96],
]
const PICTURES = {
  barn: farm(DAY, [92, 150, 70], barn([178, 48, 40])),
  snow: snow(farm(DAY, [226, 232, 240], barn([178, 48, 40]))),
  dusk: farm(DUSK, [64, 92, 72], barn([112, 44, 60])),
  gate: farm(DAY, [120, 160, 80], gate),
}

/** The picture `name`, `size` ("1376x768") large, as a PNG in base64. */
export const picture = (name, size) => {
  const [width, height] = size.split("x").map(Number)
  return png(width, height, PICTURES[name]).toString("base64")
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) process.stdout.write(picture(process.argv[2], process.argv[3]))
