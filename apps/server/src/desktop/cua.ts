import { Option, Predicate, Schema } from "effect"
import { truncate } from "../git/paths.ts"

export type CuaRelease = { readonly version: string; readonly url: string; readonly bytes: number; readonly sha256: string }
export const CUA_VERSION = "0.41.3"
const ARCHIVES: Readonly<Record<string, readonly [name: string, bytes: number, sha256: string]>> = {
  "linux-x64": [`cua-driver-rs-${CUA_VERSION}-linux-x86_64-binary.tar.gz`, 38_375_345, "a00a7bc4a648adbcbc93bfbf5a058daf71ce8838ee172e33b197aaf649ecee14"],
  "linux-arm64": [`cua-driver-rs-${CUA_VERSION}-linux-arm64-binary.tar.gz`, 37_825_705, "9fe4b3a28eb0e1df9b48b26ba56c1c454966824bdd6e0f077d59d283d7c76cc4"],
  "darwin-universal": [
    `cua-driver-rs-${CUA_VERSION}-darwin-universal-binary.tar.gz`,
    54_042_598,
    "af23b26a6e2e1cd0917536244ca0050b1447f2d344c958cdb79bfb3342282268",
  ],
}
export const pinnedRelease = (platform: string, arch: string): CuaRelease | null => {
  const key = platform === "darwin" ? "darwin-universal" : platform === "linux" && (arch === "x64" || arch === "arm64") ? `linux-${arch}` : null
  const a = key === null ? undefined : ARCHIVES[key]
  return a
    ? { version: CUA_VERSION, url: `https://github.com/trycua/cua/releases/download/cua-driver-rs-v${CUA_VERSION}/${a[0]}`, bytes: a[1], sha256: a[2] }
    : null
}
export const isVersion = (name: string): boolean => /^\d+(\.\d+)*$/u.test(name)
export const newestFirst = (versions: ReadonlyArray<string>): ReadonlyArray<string> =>
  versions.toSorted((a, b) => b.localeCompare(a, undefined, { numeric: true }))
export const unsafeArchivePath = (listing: string): string | undefined => listing.split("\n").find((p) => p.startsWith("/") || p.split("/").includes(".."))
export const SESSION_VARS = [
  "WAYLAND_DISPLAY",
  "DISPLAY",
  "XAUTHORITY",
  "DBUS_SESSION_BUS_ADDRESS",
  "XDG_CURRENT_DESKTOP",
  "XDG_SESSION_TYPE",
  "XDG_SESSION_DESKTOP",
  "HYPRLAND_INSTANCE_SIGNATURE",
  "SWAYSOCK",
  "NIRI_SOCKET",
] as const
export type Env = Readonly<Record<string, string | undefined>>
export const sessionEnv = (env: Env, linux: boolean, systemd: string, sockets: ReadonlyArray<string>): Env => {
  const out: Record<string, string | undefined> = { ...env }
  const has = (k: string) => (out[k] ?? "") !== ""
  if (linux && !has("WAYLAND_DISPLAY") && !has("DISPLAY")) {
    for (const line of systemd.split("\n")) {
      const eq = line.indexOf("=")
      const k = line.slice(0, eq)
      if (eq > 0 && SESSION_VARS.some((v) => v === k) && !has(k)) out[k] = line.slice(eq + 1)
    }
    if (!has("WAYLAND_DISPLAY") && !has("DISPLAY")) {
      const sock = sockets.find((f) => /^wayland-\d+$/u.test(f))
      if (sock !== undefined) out["WAYLAND_DISPLAY"] = sock
    }
  }
  if (has("WAYLAND_DISPLAY") && !has("CUA_DRIVER_RS_ENABLE_WAYLAND")) out["CUA_DRIVER_RS_ENABLE_WAYLAND"] = "1"
  return out
}
export const sessionKind = (env: Env, platform: string): string | null =>
  platform === "darwin" ? "macos" : (env["WAYLAND_DISPLAY"] ?? "") !== "" ? "wayland" : (env["DISPLAY"] ?? "") !== "" ? "x11" : null
export const LOCKERS = ["hyprlock", "swaylock", "gtklock", "waylock", "i3lock", "xsecurelock", "slock"] as const
export const CuaResult = Schema.Struct({
  content: Schema.optional(Schema.Array(Schema.Unknown)),
  structuredContent: Schema.optional(Schema.Unknown),
  isError: Schema.optional(Schema.Boolean),
})
export type CuaResult = typeof CuaResult.Type
export const DesktopContent = Schema.Struct({ content: Schema.Array(Schema.Unknown), isError: Schema.optional(Schema.Boolean) })
export type DesktopContent = typeof DesktopContent.Type

const isText = Schema.is(Schema.Struct({ type: Schema.Literal("text"), text: Schema.String }))
const isImage = Schema.is(Schema.Struct({ type: Schema.Literal("image"), data: Schema.String, mimeType: Schema.optional(Schema.String) }))
export const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => Predicate.isObject(v) && !Array.isArray(v)
export const text = (t: string, isError = false): DesktopContent =>
  isError ? { content: [{ type: "text", text: t }], isError } : { content: [{ type: "text", text: t }] }
export const textsOf = (content: ReadonlyArray<unknown>): string =>
  content
    .filter(isText)
    .map((c) => c.text)
    .join("\n")
export const imageOf = (r: CuaResult): { readonly data: string; readonly mime: string } | null => {
  const img = (r.content ?? []).find(isImage)
  return img ? { data: img.data, mime: img.mimeType ?? "image/png" } : null
}
export const structuredNumber = (r: CuaResult, key: string): number | null => {
  const v = isRecord(r.structuredContent) ? r.structuredContent[key] : undefined
  return typeof v === "number" && Number.isFinite(v) ? v : null
}
export const intOrNull = (v: unknown): number | null => (typeof v === "number" && Number.isInteger(v) ? v : null)
const jsonText = Schema.encodeOption(Schema.fromJsonString(Schema.Unknown))
export const forAgent = (r: CuaResult): DesktopContent => {
  const content: Array<unknown> = [...(r.content ?? [])]
  if (isRecord(r.structuredContent)) {
    const said = textsOf(content)
    const rest = Object.fromEntries(Object.entries(r.structuredContent).filter(([, v]) => !(typeof v === "string" && v.length > 40 && said.includes(v))))
    const json = Object.keys(rest).length > 0 ? Option.getOrNull(jsonText(rest)) : null
    if (json !== null) content.push({ type: "text", text: truncate(json, 30_000) })
  }
  return r.isError === true ? { content, isError: true } : { content }
}
export const resultText = (r: DesktopContent): string => truncate(textsOf(r.content), 20_000)
const quoted = (s: string): string => Option.getOrElse(jsonText(s), () => `"${s}"`)
const plain = (v: unknown): string =>
  typeof v === "string" ? v : typeof v === "number" || typeof v === "boolean" ? `${v}` : Option.getOrElse(jsonText(v), () => "")
export type Step = { readonly tool: string; readonly args?: Readonly<Record<string, unknown>> | undefined }
export const actSummary = (steps: ReadonlyArray<Step>): string => {
  const say = ({ tool: t, args = {} }: Step) =>
    (t === "type_text" || t === "type") && typeof args["text"] === "string"
      ? `type ${quoted(truncate(args["text"], 40))}`
      : t === "set_value" && args["value"] !== undefined
        ? `set ${quoted(truncate(plain(args["value"]), 40))}`
        : (t === "press_key" || t === "press") && args["key"] !== undefined && args["key"] !== null && args["key"] !== ""
          ? `press ${plain(args["key"])}`
          : t === "hotkey" && Array.isArray(args["keys"])
            ? `press ${args["keys"].map(plain).join("+")}`
            : t.replace(/_/gu, " ")
  const listed = steps.slice(0, 4).map(say).join(", ")
  return steps.length > 4 ? `${listed}, … (${steps.length} steps)` : listed === "" ? "no steps" : listed
}
export const quote = (s: string, max: number): string => quoted(truncate(s, max))
