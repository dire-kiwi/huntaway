import { Option, Schema } from "effect"
import type { BrowserKind } from "@huntaway/contracts"
import type { TeleportApp } from "./bundle.ts"

export type BrowserCatalog = {
  readonly key: string
  readonly kind: BrowserKind
  readonly label: string
  readonly config: string
  readonly elsewhere: ReadonlyArray<string>
  readonly app: TeleportApp
  readonly keyring: string | null
}
const chrome = (key: string, label: string, config = key, elsewhere: ReadonlyArray<string> = [], keyring = key): BrowserCatalog => ({
  key,
  kind: "chromium",
  label,
  config,
  elsewhere,
  app: "chrome",
  keyring,
})
export const CATALOG: ReadonlyArray<BrowserCatalog> = [
  chrome("google-chrome", "Google Chrome", "google-chrome", [], "chrome"),
  chrome("chromium", "Chromium", "chromium", ["snap/chromium/common/chromium", ".var/app/org.chromium.Chromium/config/chromium"]),
  chrome("brave", "Brave", "BraveSoftware/Brave-Browser"),
  chrome("microsoft-edge", "Microsoft Edge"),
  chrome("vivaldi", "Vivaldi"),
  {
    key: "firefox",
    kind: "firefox",
    label: "Firefox",
    config: "mozilla/firefox",
    app: "firefox",
    keyring: null,
    elsewhere: [
      ".mozilla/firefox",
      "snap/firefox/common/.mozilla/firefox",
      ".var/app/org.mozilla.firefox/config/mozilla/firefox",
      ".var/app/org.mozilla.firefox/.mozilla/firefox",
    ],
  },
]
export const rootsOf = (b: BrowserCatalog, home: string, configHome: string): ReadonlyArray<string> => [
  `${configHome}/${b.config}`,
  ...b.elsewhere.map((d) => `${home}/${d}`),
]
export const catalogFor = (key: string): BrowserCatalog | null => CATALOG.find((b) => b.key === key) ?? null

const decodeLocalState = Schema.decodeUnknownOption(
  Schema.fromJsonString(
    Schema.Struct({
      profile: Schema.optional(
        Schema.Struct({ info_cache: Schema.optional(Schema.Record(Schema.String, Schema.Struct({ name: Schema.optional(Schema.String) }))) }),
      ),
    }),
  ),
)
export const chromiumProfiles = (localState: string | null): ReadonlyArray<{ readonly id: string; readonly label: string }> => {
  const cache = localState === null ? undefined : Option.getOrUndefined(decodeLocalState(localState))?.profile?.info_cache
  if (cache === undefined || Object.keys(cache).length === 0) return [{ id: "Default", label: "Default" }]
  return Object.entries(cache)
    .map(([id, info]) => ({ id, label: info.name !== undefined && info.name.trim() !== "" ? info.name : id }))
    .toSorted((a, b) => (a.id === "Default" ? -1 : b.id === "Default" ? 1 : a.id.localeCompare(b.id)))
}
export const firefoxProfiles = (ini: string | null): ReadonlyArray<{ readonly id: string; readonly label: string }> => {
  if (ini === null) return []
  const out: Array<{ id: string; label: string }> = []
  let cur: { name?: string; path?: string } | null = null
  const flush = () => {
    if (cur?.path !== undefined) out.push({ id: cur.path, label: cur.name !== undefined && cur.name !== "" ? cur.name : cur.path })
    cur = null
  }
  for (const raw of ini.split(/\r?\n/u)) {
    const line = raw.trim()
    if (/^\[Profile/iu.test(line)) {
      flush()
      cur = {}
    } else if (cur !== null) {
      const eq = line.indexOf("=")
      if (eq < 0) continue
      const k = line.slice(0, eq).trim().toLowerCase()
      const v = line.slice(eq + 1).trim()
      if (k === "name") cur.name = v
      else if (k === "path") cur.path = v
    }
  }
  flush()
  return out
}
