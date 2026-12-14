import { Base64 } from "effect/encoding"

export type TeleportApp = "chrome" | "firefox"
export type CookieRow = {
  readonly host_key: string
  readonly name: string
  readonly value: Uint8Array
  readonly path: string
  readonly expires_utc: number
  readonly is_secure: boolean
  readonly is_httponly: boolean
  readonly samesite: number
  readonly creation_utc?: number | undefined
  readonly last_access_utc?: number | undefined
}
export type StorageItem = { readonly origin: string; readonly key: string; readonly value: string }
export type BundleFile = { readonly path: string; readonly mode: number; readonly bytes: Uint8Array }
export type BundleEntry = { readonly path: string; readonly mode: number; readonly value: unknown }

export const signInEntries = (app: TeleportApp, cookies: ReadonlyArray<CookieRow>, storage: ReadonlyArray<StorageItem>): ReadonlyArray<BundleEntry> => [
  { path: app === "chrome" ? "tabs.json" : "firefox/tabs.json", mode: 0o644, value: [] },
  {
    path: "cookies.json",
    mode: 0o600,
    value: cookies.map(({ creation_utc, last_access_utc, value, ...c }) => ({
      ...c,
      value: Base64.encode(value),
      ...(creation_utc === undefined ? {} : { creation_utc }),
      ...(last_access_utc === undefined ? {} : { last_access_utc }),
    })),
  },
  { path: "localstorage.json", mode: 0o600, value: storage },
]

export const manifestValue = (app: TeleportApp, parts: ReadonlyArray<BundleFile>, sums: ReadonlyArray<string>): unknown => ({
  provider_id: app,
  app_display_name: app === "chrome" ? "Chromium" : "Firefox",
  scope: "full_profile",
  entries: parts.map((f, i) => ({ rel_path: f.path, mode: f.mode, byte_len: f.bytes.length, sha256: sums[i] ?? "" })),
})

const BLOCK = 512
const encoder = new TextEncoder()
const octal = (n: number, width: number): string => `${n.toString(8).padStart(width - 1, "0")}\0`

export const tar = (files: ReadonlyArray<BundleFile>): Uint8Array => {
  const out = new Uint8Array(files.reduce((n, f) => n + BLOCK + Math.ceil(f.bytes.length / BLOCK) * BLOCK, 2 * BLOCK))
  let at = 0
  for (const f of files) {
    const h = new Uint8Array(BLOCK)
    const put = (pos: number, s: string) => h.set(encoder.encode(s), pos)
    put(0, f.path)
    put(100, octal(f.mode, 8))
    put(108, octal(0, 8))
    put(116, octal(0, 8))
    put(124, octal(f.bytes.length, 12))
    put(136, octal(0, 12))
    h.fill(0x20, 148, 156)
    put(156, "0")
    put(257, "ustar\u000000")
    put(
      148,
      `${h
        .reduce((a, b) => a + b, 0)
        .toString(8)
        .padStart(6, "0")}\0 `,
    )
    out.set(h, at)
    out.set(f.bytes, at + BLOCK)
    at += BLOCK + Math.ceil(f.bytes.length / BLOCK) * BLOCK
  }
  return out
}
