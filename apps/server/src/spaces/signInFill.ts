import { Effect, Option, Redacted, Schema } from "effect"
import { Invalid, Unavailable } from "@huntaway/contracts"
import type { NotFound, SignedIn } from "@huntaway/contracts"
import { CuaResult, intOrNull, isRecord, textsOf } from "../desktop/cua.ts"
import type { DriverAnswer } from "./spacesd.ts"

export const originOf = (url: string): string | null => {
  const t = url.trim()
  if (!URL.canParse(t)) return null
  const u = new URL(t)
  return u.protocol === "http:" || u.protocol === "https:" ? u.origin.toLowerCase() : null
}
export const maskUsername = (username: string): string => {
  const at = username.lastIndexOf("@")
  return `${(at > 0 ? username.slice(0, at) : username).slice(0, 1)}***${at > 0 ? username.slice(at) : ""}`
}
export const scrub = (text: string, secret: string): string => {
  if (secret === "") return text
  const enc = encodeURIComponent(secret)
  const form = new URLSearchParams({ p: secret }).toString().slice(2)
  return [...new Set([secret, enc, enc.replaceAll("%20", "+"), form, form.replaceAll("+", "%20")])].reduce((t, f) => t.split(f).join("***"), text)
}
export const carries = (url: string, secret: string): boolean => {
  if (secret === "") return false
  if (scrub(url, secret) !== url) return true
  if (!URL.canParse(url)) return false
  const u = new URL(url)
  return [u.search.slice(1), u.hash.slice(1)].some((part) => [...new URLSearchParams(part).values()].some((v) => v.includes(secret)))
}
export const shownAddress = (url: string, secret: string): string => {
  if (!URL.canParse(url)) return url === "" ? "" : scrub(url, secret)
  const u = new URL(url)
  return scrub(u.protocol === "http:" || u.protocol === "https:" ? `${u.origin}${u.pathname}` : url, secret)
}

export type Field = { readonly ref: string; readonly kind: string }
export type LoginFields = { readonly username: Field | null; readonly password: Field; readonly submit: string | null }
const decodeRef = Schema.decodeUnknownOption(Schema.Struct({ ref: Schema.String, node: Schema.String, label: Schema.NullOr(Schema.String) }))
const USERNAME_TYPES = new Set(["text", "email", "tel", "username"])
const attr = (label: string | null, key: string): string | null =>
  (label ?? "")
    .split(/\s+/u)
    .find((kv) => kv.startsWith(`${key}=`))
    ?.slice(key.length + 1) ?? null

export const pickLoginFields = (refs: ReadonlyArray<unknown>): LoginFields | null => {
  const rows = refs.flatMap((r) => Option.toArray(decodeRef(r)).map((d) => ({ ref: d.ref, label: d.label, node: d.node.toLowerCase() })))
  const pw = rows.findIndex((r) => r.node === "input" && attr(r.label, "type") === "password")
  const found = rows[pw]
  if (found === undefined) return null
  const user = rows
    .slice(0, pw)
    .toReversed()
    .find((r) => r.node === "input" && USERNAME_TYPES.has(attr(r.label, "type") ?? "text"))
  const after = rows.slice(pw + 1)
  const submit =
    after.find((r) => (r.node === "button" || r.node === "input") && attr(r.label, "type") === "submit") ??
    after.find((r) => r.node === "button" && attr(r.label, "type") !== "button")
  return {
    username: user ? { ref: user.ref, kind: attr(user.label, "type") ?? "text" } : null,
    password: { ref: found.ref, kind: "password" },
    submit: submit?.ref ?? null,
  }
}

export type DriverCall = (tool: string, args: Readonly<Record<string, unknown>>) => Effect.Effect<DriverAnswer, NotFound | Unavailable>
export type Fill = {
  readonly url: string
  readonly origin: string
  readonly username: string
  readonly password: Redacted.Redacted
  readonly fresh: string
  readonly session?: string | undefined
  readonly target_id?: string | undefined
  readonly tab_id?: string | undefined
}

const decodeResult = Schema.decodeUnknownOption(CuaResult)
const field = (v: unknown, key: string): unknown => (isRecord(v) ? v[key] : undefined)
const str = (v: unknown, key: string): string | null => {
  const x = field(v, key)
  return typeof x === "string" ? x : null
}
const int = (v: unknown, key: string): number | null => intOrNull(field(v, key))
const list = (v: unknown, key: string): ReadonlyArray<unknown> => {
  const x = field(v, key)
  return Array.isArray(x) ? x : []
}
const unavailable = (reason: string) => new Unavailable({ what: "space", reason })
const poll = Effect.fnUntraced(function* <A, E>(times: number, step: Effect.Effect<A | null, E>) {
  for (let i = 0; i < times; i++) {
    if (i > 0) yield* Effect.sleep("250 millis")
    const r = yield* step
    if (r !== null) return r
  }
  return null
})

export const fillSignIn = Effect.fn("signInFill.fillSignIn")(function* (call: DriverCall, fill: Fill) {
  const secret = Redacted.value(fill.password)
  const ok = Effect.fnUntraced(function* (tool: string, args: Readonly<Record<string, unknown>>) {
    const a = yield* call(tool, args).pipe(Effect.mapError((e) => (e._tag === "Unavailable" ? unavailable(scrub(e.reason, secret)) : e)))
    if ("error" in a) return yield* unavailable(scrub(a.error, secret))
    const r = Option.getOrNull(decodeResult(a.result))
    if (r === null) return yield* unavailable(`Cua Driver's answer to ${tool} didn't parse`)
    const sc = r.structuredContent
    if (r.isError === true || str(sc, "status") === "refused" || str(sc, "effect") === "refused") {
      const said = textsOf(r.content ?? [])
      return yield* unavailable(scrub(`Cua Driver's ${tool} refused: ${said === "" ? "no reason given" : said}`, secret))
    }
    return sc
  })

  if ((fill.target_id === undefined) !== (fill.tab_id === undefined))
    return yield* new Invalid({ field: "tab_id", reason: "Name both the tab's target_id and tab_id, or neither." })

  const label = fill.session ?? fill.fresh
  const session = { session: label }
  let target = fill.target_id ?? ""
  let tab = fill.tab_id ?? ""
  if (fill.target_id === undefined) {
    const pid = int(yield* ok("browser_prepare", { ...session, allow_launch: true, profile: { mode: "isolated_new" } }), "prepared_pid")
    if (pid === null) return yield* unavailable("Cua Driver's browser_prepare gave no browser")
    const win = yield* poll(
      40,
      Effect.map(
        ok("list_windows", session),
        (ws) => list(ws, "windows").flatMap((w) => (int(w, "pid") === pid && int(w, "window_id") !== null ? [int(w, "window_id")] : []))[0] ?? null,
      ),
    )
    if (win === null) return yield* unavailable("The browser Cua Driver opened never showed a window.")
    const bound = yield* ok("get_browser_state", { ...session, pid, window_id: win })
    const tabs = list(bound, "tabs")
    target = str(bound, "target_id") ?? ""
    tab = str(tabs.find((t) => field(t, "active") === true) ?? tabs[0], "tab_id") ?? ""
    if (target === "" || tab === "") return yield* unavailable("Cua Driver found no tab in the browser it opened.")
    yield* ok("browser_navigate", { ...session, target_id: target, tab_id: tab, url: fill.url })
  }
  const ids = { ...session, target_id: target, tab_id: tab }

  const seen: { page: string | null } = { page: null }
  const fields = yield* poll(
    20,
    Effect.map(ok("get_browser_state", ids), (snap) => {
      seen.page = originOf(str(snap, "url") ?? "")
      const f = pickLoginFields(list(snap, "refs"))
      return seen.page === fill.origin ? f : null
    }),
  )
  if (seen.page !== fill.origin)
    return yield* new Invalid({
      field: "page",
      reason: `The tab is on ${seen.page ?? "no web page"}, not ${fill.origin}: a sign-in is typed only on its own site.`,
    })
  if (fields === null) return yield* new Invalid({ field: "page", reason: `There's no password field on the page: open ${fill.origin}'s sign-in page first.` })

  if (fields.username !== null && fill.username !== "")
    yield* ok("browser_type", { ...ids, ref: fields.username.ref, text: fill.username, replace: fields.username.kind !== "email" })
  yield* ok("browser_type", { ...ids, ref: fields.password.ref, text: secret, replace: true })
  if (fields.submit !== null) yield* ok("browser_click", { ...ids, ref: fields.submit, delivery_mode: "foreground" })

  let after = ""
  yield* poll(
    8,
    Effect.map(Effect.option(ok("get_browser_state", ids)), (snap) => {
      if (Option.isNone(snap)) return null
      after = str(snap.value, "url") ?? after
      return fields.submit === null || pickLoginFields(list(snap.value, "refs")) === null ? true : null
    }),
  )
  const leaked = carries(after, secret)
  if (leaked && URL.canParse(after)) {
    const u = new URL(after)
    yield* Effect.ignore(ok("browser_navigate", { ...ids, url: `${u.origin}${u.pathname}` }))
  }
  return {
    origin: fill.origin,
    username_hint: maskUsername(fill.username),
    submitted: fields.submit !== null,
    page_url: shownAddress(after, secret),
    password_in_address: leaked,
    session: label,
    target_id: target,
    tab_id: tab,
  } satisfies SignedIn
})
