import { assert, it } from "@effect/vitest"
import type { Effect } from "effect"
import { Option, Schema } from "effect"

export type Line = unknown
export const eq = (actual: unknown, expected: unknown, msg?: string) => assert.deepStrictEqual(actual, expected, msg)
export const is = (actual: unknown, expected: unknown, msg?: string) => assert.strictEqual(actual, expected, msg)
export const at = (v: unknown, ...path: ReadonlyArray<string | number>): unknown =>
  path.reduce<unknown>((x, k) => (typeof x === "object" && x !== null ? Reflect.get(x, k) : undefined), v)

const Json = Schema.fromJsonString(Schema.Unknown)
export const parse = (line: string): Line => Option.getOrUndefined(Schema.decodeOption(Json)(line))
export const text = (value: unknown): string => Option.getOrElse(Schema.encodeOption(Json)(value), () => "null")
export const lines = (s: string): ReadonlyArray<Line> => s.split("\n").filter(Boolean).map(parse)
export const userMsg = (uuid: string, content: unknown) => ({ type: "user", uuid, message: { role: "user", content } })
export const byMethod = (list: ReadonlyArray<Line>, method: string | undefined) => list.filter((v) => at(v, "method") === method)
export const firstParam = (list: ReadonlyArray<Line>, method: string, ...path: ReadonlyArray<string | number>) =>
  at(byMethod(list, method)[0], "params", ...path)
export const isRequest = (v: Line): boolean => at(v, "id") !== undefined && at(v, "method") !== undefined
export const replyOf = (out: ReadonlyArray<Line>): unknown =>
  at(
    out.findLast((v) => at(v, "method") === "item/completed" && at(v, "params", "item", "type") === "agentMessage"),
    "params",
    "item",
    "text",
  )
export const turnStatuses = (out: ReadonlyArray<Line>) => byMethod(out, "turn/completed").map((v) => at(v, "params", "turn", "status"))
export const liveTest = <E>(name: string, effect: Effect.Effect<void, E>, ms = 30_000) => it.live(name, () => effect, ms)

/** What runs `entry` (`codex-run`…): this server's own, or that of the server at `HUNTAWAY_TEST_BIN` (rust/server). */
export const runs = (entry: string): readonly [string, ReadonlyArray<string>] => {
  const bin = process.env["HUNTAWAY_TEST_BIN"]
  const file = new URL(`../../../${entry}.ts`, import.meta.url).pathname
  return bin ? [bin, [entry]] : [process.execPath, ["--disable-warning=ExperimentalWarning", file]]
}
