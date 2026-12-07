import { Option, Schema } from "effect"
import { Timestamp } from "@huntaway/contracts"
import type { UsageLimit } from "@huntaway/contracts"
import { parseTime } from "../../profiles/usage/limits.ts"

// HE-150: an Antigravity account's plan limits, as `agy usage --json` (1.5.22 and later) prints them: groups of models
// metered apart (Gemini; Claude and GPT), each with a 5-hour and a weekly limit.

const UsageOutput = Schema.Struct({
  status: Schema.Literal("SUCCESS"),
  command: Schema.Struct({
    data: Schema.Struct({
      groups: Schema.Array(
        Schema.Struct({
          name: Schema.optional(Schema.String),
          buckets: Schema.optional(
            Schema.Array(
              Schema.Struct({
                id: Schema.String,
                name: Schema.optional(Schema.String),
                window: Schema.optional(Schema.String),
                remaining_fraction: Schema.optional(Schema.Finite),
                reset_time: Schema.optional(Schema.String),
              }),
            ),
          ),
        }),
      ),
    }),
  }),
})
const decodeOutput = Schema.decodeUnknownOption(Schema.fromJsonString(UsageOutput))

const WINDOWS = new Map([
  ["5h", "5-hour"],
  ["weekly", "Weekly"],
])

/** The limits in `agy usage --json`'s output, each group's 5-hour one first; null if it doesn't read or has none. */
export const antigravityLimits = (stdout: string): ReadonlyArray<UsageLimit> | null => {
  const output = Option.getOrNull(decodeOutput(stdout.trim()))
  if (output === null) return null
  const limits = output.command.data.groups.flatMap((g) => {
    // "Gemini Models", "Claude and GPT models".
    const group = (g.name ?? "").replace(/\s+models$/i, "").trim() || "Antigravity"
    return (g.buckets ?? [])
      .toSorted((a, b) => Number(b.window === "5h") - Number(a.window === "5h"))
      .flatMap((b): ReadonlyArray<UsageLimit> => {
        if (b.remaining_fraction === undefined) return []
        const used = Math.min(1, Math.max(0, 1 - b.remaining_fraction))
        // A limit nothing has been used of resets at the epoch: its window hasn't begun.
        const resets = b.reset_time !== undefined && (parseTime(b.reset_time) ?? 0) > 0 ? Timestamp.make(b.reset_time) : null
        const window = WINDOWS.get(b.window ?? "") ?? b.name ?? b.id
        return [{ id: b.id, label: `${group} · ${window}`, group, percent: Math.round(used * 1000) / 10, resets_at: resets }]
      })
  })
  return limits.length > 0 ? limits : null
}
