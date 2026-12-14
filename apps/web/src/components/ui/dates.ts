import { DateTime, Option } from "effect"

export type At = string | number

export const millisOf = (at: At): number => Option.match(DateTime.make(at), { onNone: () => Number.NaN, onSome: DateTime.toEpochMillis })
export const isoOf = (at: At): string => DateTime.formatIso(DateTime.makeUnsafe(at))

const DATE_FIELDS = ["weekday", "year", "month", "day", "dateStyle"] as const
const TIME_FIELDS = ["dayPeriod", "hour", "minute", "second", "fractionalSecondDigits", "timeStyle"] as const
const DATE_DEFAULTS: Intl.DateTimeFormatOptions = { year: "numeric", month: "numeric", day: "numeric" }
const TIME_DEFAULTS: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "numeric", second: "numeric" }

const has = (options: Intl.DateTimeFormatOptions, fields: ReadonlyArray<keyof Intl.DateTimeFormatOptions>) => fields.some((f) => options[f] !== undefined)

function format(at: At, locales: Intl.LocalesArgument, options: Intl.DateTimeFormatOptions, fill: "any" | "date" | "time"): string {
  const ms = millisOf(at)
  if (Number.isNaN(ms)) return "Invalid Date"
  const needed = fill === "date" ? !has(options, DATE_FIELDS) : fill === "time" ? !has(options, TIME_FIELDS) : !has(options, [...DATE_FIELDS, ...TIME_FIELDS])
  const defaults = fill === "date" ? DATE_DEFAULTS : fill === "time" ? TIME_DEFAULTS : { ...DATE_DEFAULTS, ...TIME_DEFAULTS }
  return new Intl.DateTimeFormat(locales, needed ? { ...options, ...defaults } : options).format(ms)
}

export const localeString = (at: At, options: Intl.DateTimeFormatOptions = {}, locales?: Intl.LocalesArgument) => format(at, locales, options, "any")
export const localeDateString = (at: At, options: Intl.DateTimeFormatOptions = {}, locales?: Intl.LocalesArgument) => format(at, locales, options, "date")
export const localeTimeString = (at: At, options: Intl.DateTimeFormatOptions = {}, locales?: Intl.LocalesArgument) => format(at, locales, options, "time")

const LOCAL = DateTime.zoneMakeLocal()
export const local = (at: At): DateTime.Zoned => DateTime.makeZonedUnsafe(at, { timeZone: LOCAL })
export const localParts = (at: At): DateTime.DateTime.PartsWithWeekday => DateTime.toParts(local(at))
export const localMillis = (parts: Partial<DateTime.DateTime.Parts>): number =>
  DateTime.toEpochMillis(DateTime.makeZonedUnsafe(parts, { timeZone: LOCAL, adjustForTimeZone: true }))
