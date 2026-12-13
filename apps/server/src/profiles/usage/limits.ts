import { DateTime, Option } from "effect"
import { Timestamp } from "@huntaway/contracts"
import type { UsageAccount, UsageLimit } from "@huntaway/contracts"
import { field, isRecord } from "../../platform/json.ts"

export { field }

const RFC3339 = /^\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$/
export const parseTime = (t: string): number | null =>
  RFC3339.test(t) ? Option.match(DateTime.make(t.replace(" ", "T")), { onNone: () => null, onSome: DateTime.toEpochMillis }) : null

export const rfc3339 = (secs: number): Timestamp =>
  Timestamp.make(
    DateTime.formatIso(DateTime.makeUnsafe(secs * 1000))
      .replace(/\.000Z$/, "Z")
      .replace(/Z$/, "+00:00"),
  )

export const timestamp = (secs: number): Timestamp => Timestamp.make(DateTime.formatIso(DateTime.makeUnsafe(secs * 1000)).replace(/\.\d+Z$/, "Z"))

export const RESET_GRACE_MS = 60_000
export const isResetDue = (limitResetAt: string, now: number): boolean => {
  const t = parseTime(limitResetAt)
  return t === null || t + RESET_GRACE_MS <= now
}

export const parseLimits = (v: unknown): Array<UsageLimit> => {
  const list = field(v, "limits")
  if (Array.isArray(list)) {
    const out: Array<UsageLimit> = []
    for (const l of list) {
      const percent = field(l, "percent")
      const kind = field(l, "kind")
      if (typeof percent !== "number" || typeof kind !== "string") continue
      const name = field(field(field(l, "scope"), "model"), "display_name")
      const model = typeof name === "string" ? name : null
      const [id, label] =
        kind === "session"
          ? ["session", "Session"]
          : kind === "weekly_all"
            ? ["weekly", "Weekly"]
            : model !== null && field(l, "group") === "weekly"
              ? [`weekly:${model.toLowerCase()}`, `Weekly · ${model}`]
              : [kind, kind.replaceAll("_", " ")]
      const resets = field(l, "resets_at")
      out.push({ id, label, percent, resets_at: typeof resets === "string" ? Timestamp.make(resets) : null })
    }
    return out
  }
  const out: Array<UsageLimit> = []
  for (const [key, id, label] of [
    ["five_hour", "session", "Session"],
    ["seven_day", "weekly", "Weekly"],
    ["seven_day_opus", "weekly:opus", "Weekly · Opus"],
    ["seven_day_sonnet", "weekly:sonnet", "Weekly · Sonnet"],
  ] as const) {
    const w = field(v, key)
    const utilization = field(w, "utilization")
    if (typeof utilization !== "number") continue
    const resets = field(w, "resets_at")
    out.push({ id, label, percent: utilization, resets_at: typeof resets === "string" ? Timestamp.make(resets) : null })
  }
  return out
}

const orderKey = (l: UsageLimit) => [l.id !== "session" ? 1 : 0, l.id !== "weekly" ? 1 : 0] as const
const order = (a: UsageLimit, b: UsageLimit): number => {
  const [x, y] = [orderKey(a), orderKey(b)]
  return x[0] - y[0] || x[1] - y[1] || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
}

export const mergeLimits = (limits: ReadonlyArray<UsageLimit>, fresh: ReadonlyArray<UsageLimit>): Array<UsageLimit> => {
  const out = [...limits]
  for (const l of fresh) {
    const i = out.findIndex((x) => x.id === l.id)
    if (i >= 0) out[i] = l
    else out.push(l)
  }
  return out.toSorted(order)
}

const poolKey = (l: UsageLimit): readonly [number, number] => [l.percent > 0 ? 0 : 1, (l.resets_at !== null ? parseTime(l.resets_at) : null) ?? Infinity]

export const poolLimits = (accounts: ReadonlyArray<UsageAccount>): Array<UsageLimit> => {
  const out: Array<UsageLimit> = []
  for (const l of accounts.flatMap((a) => a.limits)) {
    const i = out.findIndex((x) => x.id === l.id)
    const have = out[i]
    if (have === undefined) {
      out.push({ ...l })
      continue
    }
    const [a, b] = [poolKey(l), poolKey(have)]
    if (a[0] < b[0] || (a[0] === b[0] && a[1] < b[1])) out[i] = { ...l }
  }
  return out
}

export type OutNews = { readonly _tag: "Out"; readonly until: Timestamp | null } | { readonly _tag: "Allowed" } | { readonly _tag: "Unsaid" }

export const readRateLimit = (v: unknown): { readonly out: OutNews; readonly limits: Array<UsageLimit> } => {
  const info = field(v, "rate_limit_info")
  const status = field(info, "status")
  const overageStatus = field(info, "overageStatus")
  const overage = field(info, "isUsingOverage") === true || overageStatus === "allowed" || overageStatus === "allowed_warning"
  const resetsAt = field(info, "resetsAt")
  const out: OutNews =
    typeof status !== "string"
      ? { _tag: "Unsaid" }
      : status === "rejected" && !overage
        ? { _tag: "Out", until: typeof resetsAt === "number" && Number.isInteger(resetsAt) ? timestamp(resetsAt) : null }
        : { _tag: "Allowed" }
  const windows = field(info, "unifiedWindows")
  const limits: Array<UsageLimit> = []
  for (const [key, id, label] of [
    ["five_hour", "session", "Session"],
    ["seven_day", "weekly", "Weekly"],
  ] as const) {
    const w = field(windows, key)
    const util = field(w, "utilization")
    if (typeof util !== "number") continue
    const r = field(w, "resetsAt")
    limits.push({ id, label, percent: Math.round(util * 1000) / 10, resets_at: typeof r === "number" && Number.isInteger(r) ? rfc3339(r) : null })
  }
  return { out, limits }
}

export const showsFiveHour = (v: unknown): boolean | null => {
  const info = field(v, "rate_limit_info")
  const windows = field(info, "unifiedWindows")
  const type = field(info, "rateLimitType")
  if (!isRecord(windows) && typeof type !== "string") return null
  return isRecord(field(windows, "five_hour")) || type === "five_hour"
}

export const codexOutUntil = (limits: ReadonlyArray<UsageLimit>): Timestamp | null => {
  let until: number | null = null
  for (const l of limits) {
    if (l.percent < 100 || l.resets_at === null) continue
    const t = parseTime(l.resets_at)
    if (t !== null && (until === null || t > until)) until = t
  }
  return until === null ? null : timestamp(Math.floor(until / 1000))
}
