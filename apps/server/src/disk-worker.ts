import { lstatSync, readdirSync, readFileSync } from "node:fs"
import type { Stats } from "node:fs"
import { availableParallelism, getPriority, setPriority } from "node:os"
import { isMainThread, parentPort, Worker } from "node:worker_threads"

// `Disk`'s walk (docs/plan/06-server.md, HE-182), a process of its own: it reads the folders to measure from stdin as
// JSON (`[{ root, skip }]`), shares them between threads that walk with synchronous calls (many times faster than one
// asynchronous `lstat` per file through the server's thread pool), and prints `[{ bytes, files } | null]` in their
// order. Plain Node: it starts per report and handles millions of files, so it does not load effect.

type Walk = { readonly root: string; readonly skip: ReadonlyArray<string> }
type Size = { readonly bytes: number; readonly files: number }
type Answer = { readonly index: number; readonly size: Size | null }

const MAX_THREADS = 8

const info = (path: string): Stats | undefined => {
  try {
    return lstatSync(path, { throwIfNoEntry: false })
  } catch {
    return undefined
  }
}
const names = (dir: string): ReadonlyArray<string> => {
  try {
    return readdirSync(dir)
  } catch {
    return []
  }
}

/** What the files under `root` take on disk, without the folders in `skip` (normalized paths); a hard-linked file counts once. */
const measure = ({ root, skip }: Walk): Size | null => {
  if (info(root)?.isDirectory() !== true) return null
  const skipped = new Set(skip)
  const seen = new Set<string>()
  let bytes = 0
  let files = 0
  const stack = [root]
  for (let dir = stack.pop(); dir !== undefined; dir = stack.pop()) {
    const prefix = dir.endsWith("/") ? dir : `${dir}/`
    for (const name of names(dir)) {
      const path = prefix + name
      const found = info(path)
      if (found === undefined) continue
      if (found.isDirectory()) {
        if (!skipped.has(path)) stack.push(path)
      } else {
        if (found.nlink > 1) {
          const id = `${found.dev}:${found.ino}`
          if (seen.has(id)) continue
          seen.add(id)
        }
        files += 1
      }
      bytes += found.blocks * 512
    }
  }
  return { bytes, files }
}

/** The agents and the server come first (the threads inherit it). A courtesy: a server that is nicer already stays so, as only root may go back. */
const lowerPriority = () => {
  try {
    if (getPriority() < 10) setPriority(10)
  } catch {
    // It measures at the priority it has.
  }
}

const main = () => {
  lowerPriority()
  const walks: ReadonlyArray<Walk> = JSON.parse(readFileSync(0, "utf8"))
  const sizes: Array<Size | null> = walks.map(() => null)
  let next = 0
  let left = walks.length
  const finish = () => process.stdout.write(JSON.stringify(sizes))
  if (left === 0) finish()
  for (let n = Math.min(MAX_THREADS, availableParallelism(), walks.length); n > 0; n--) {
    const worker = new Worker(new URL(import.meta.url))
    const give = () => {
      const index = next++
      const walk = walks[index]
      if (walk === undefined) void worker.terminate()
      else worker.postMessage({ index, walk })
    }
    worker.on("message", ({ index, size }: Answer) => {
      sizes[index] = size
      left -= 1
      if (left === 0) finish()
      give()
    })
    give()
  }
}

if (isMainThread) main()
else parentPort?.on("message", ({ index, walk }: { readonly index: number; readonly walk: Walk }) => parentPort?.postMessage({ index, size: measure(walk) }))
