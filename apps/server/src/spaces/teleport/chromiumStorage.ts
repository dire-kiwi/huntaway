import type { StorageItem } from "./bundle.ts"
import { latest, readLog, readTable } from "./leveldb.ts"

export type StorageFile = { readonly name: string; readonly bytes: Uint8Array }
const u16le = new TextDecoder("utf-16le")
const decodeString = (b: Uint8Array): string | null =>
  b.length === 0 ? null : b[0] === 0 ? u16le.decode(b.subarray(1)) : Array.from(b.subarray(1), (c) => String.fromCharCode(c)).join("")
const readFolder = (files: ReadonlyArray<StorageFile>): Map<string, Uint8Array> =>
  latest(files.map((f) => (f.name.endsWith(".log") ? readLog(f.bytes) : f.name.endsWith(".ldb") || f.name.endsWith(".sst") ? readTable(f.bytes) : [])))

export const storageOrigins = (files: ReadonlyArray<StorageFile>): ReadonlyArray<string> => {
  const origins = new Set<string>()
  for (const k of readFolder(files).keys()) {
    if (k.startsWith("META:")) origins.add(k.slice(5))
    else if (k.startsWith("_") && k.indexOf("\0") > 1) origins.add(k.slice(1, k.indexOf("\0")))
  }
  return [...origins]
}
export const storageItems = (files: ReadonlyArray<StorageFile>, origins: ReadonlySet<string>): ReadonlyArray<StorageItem> => {
  const out: Array<StorageItem> = []
  for (const [k, v] of readFolder(files)) {
    const nul = k.startsWith("_") ? k.indexOf("\0") : -1
    const origin = nul < 0 ? "" : k.slice(1, nul)
    if (nul < 0 || !origins.has(origin)) continue
    const key = decodeString(Uint8Array.from(k.slice(nul + 1), (c) => c.charCodeAt(0) & 0xff))
    const value = decodeString(v)
    if (key !== null && value !== null) out.push({ origin, key, value })
  }
  return out
}
