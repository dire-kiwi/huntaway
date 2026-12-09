import { readdir, readFile, rm, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { promisify } from "node:util"
import { brotliCompress, constants, gzip } from "node:zlib"

// Writes `<file>.br` and `<file>.gz` beside each text or wasm file of a UI build that compression shrinks, so the server
// sends them to a browser that accepts them without compressing on each request (apps/server/src/http/routes.ts,
// StaticUi; rust/server/src/ui.rs; docs/plan/09-frontend.md, The bundle). The React build does it as it ends
// (apps/web/vite.config.ts), the GPUI build from rust/web/build.sh.

const brotli = promisify(brotliCompress)
const gz = promisify(gzip)

/** The files the server has a type for when it sends a variant (apps/server/src/http/routes.ts, `compressibleTypes`). */
const compressible = /\.(js|mjs|css|html|svg|json|webmanifest|txt|xml|ttf|wasm)$/

/** Compresses the files under `dir`, brotli at `quality`: 11, its best, takes a minute over the GPUI build's wasm, 9 seconds. */
export async function precompress(dir: string, quality: number = constants.BROTLI_MAX_QUALITY): Promise<void> {
  const files = (await readdir(dir, { recursive: true })).filter((f) => compressible.test(f))
  await Promise.all(files.map((f) => writeVariants(join(dir, f), quality)))
}

async function writeVariants(file: string, quality: number): Promise<void> {
  // An earlier build's go first: the server would send them for this one.
  await Promise.all([rm(`${file}.br`, { force: true }), rm(`${file}.gz`, { force: true })])
  const raw = await readFile(file)
  if (raw.length < 1024) return
  const [br, gzipped] = await Promise.all([
    brotli(raw, { params: { [constants.BROTLI_PARAM_QUALITY]: quality, [constants.BROTLI_PARAM_SIZE_HINT]: raw.length } }),
    gz(raw, { level: 9 }),
  ])
  // A variant is kept only when it saves a tenth or more. Each encoding has its own size, so its own ETag (the server's
  // tags are size and time).
  if (br.length <= raw.length * 0.9) await writeFile(`${file}.br`, br)
  if (gzipped.length <= raw.length * 0.9 && gzipped.length !== br.length) await writeFile(`${file}.gz`, gzipped)
}
