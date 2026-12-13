import { Option, Schema } from "effect"

export const JsonUnknown = Schema.fromJsonString(Schema.Unknown)

export const decodeJson = (text: string): Option.Option<unknown> => Schema.decodeOption(JsonUnknown)(text)

export const encodeJson = (value: unknown, fallback = "null"): string => Option.getOrElse(Schema.encodeOption(JsonUnknown)(value), () => fallback)

export const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => typeof v === "object" && v !== null && !Array.isArray(v)

export const field = (v: unknown, key: string): unknown => (isRecord(v) ? v[key] : undefined)

export const str = (v: unknown): string | null => (typeof v === "string" ? v : null)

export const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null)

export const bool = (v: unknown): boolean | null => (typeof v === "boolean" ? v : null)
