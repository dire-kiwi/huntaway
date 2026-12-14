import { describe, expect, it } from "@effect/vitest"
import type { Call, Item, PromptData } from "../../src/components/task/thread/threadModel"
import { finishedTurns, workedMs } from "../../src/components/task/thread/turnFold"

const call = (id: string, isError = false): Call => ({ id, name: "Bash", input: {}, result: { content: "", isError } })
const tools = (key: string, ...calls: Call[]): Item => ({ type: "tools", key, calls })
const user = (key: string, steered?: boolean): Item => ({ type: "user", key, text: "Go", ...(steered ? { steered } : {}) })
const text = (key: string): Item => ({ type: "text", key, text: "Looking" })
const thinking = (key: string): Item => ({ type: "thinking", key, text: "The answer is B" })
const result = (key: string, duration_ms = 130_000): Item => ({ type: "result", key, data: { subtype: "success", is_error: false, duration_ms } })
const prompt = (key: string, data: Partial<PromptData> = {}): Item => ({
  type: "permission",
  key,
  data: { request_id: key, status: "allowed", tool_name: "Bash", input: {}, ...data },
})
const worked = (duration_ms?: number) => workedMs({ subtype: "success", is_error: false, ...(duration_ms === undefined ? {} : { duration_ms }) })

describe("finishedTurns", () => {
  it("folds a finished turn's tool groups and result line, leaving its text, at its first tool group", () => {
    const [turn, ...rest] = finishedTurns([
      user("1"),
      text("2.0"),
      tools("t1", call("a"), call("b")),
      text("2.1"),
      tools("t2", call("c")),
      text("2.2"),
      result("r"),
    ])
    expect([rest, turn?.at, [...(turn?.folded ?? [])], turn?.calls, turn?.waited, turn?.failed]).toEqual([
      [],
      "t1",
      ["t1", "t2", "r"],
      ["a", "b", "c"],
      false,
      false,
    ])
  })

  it("leaves a running turn, and one without tool calls, open", () => {
    expect(finishedTurns([user("1"), tools("t1", call("a")), text("2")])).toEqual([])
    expect(finishedTurns([user("1"), text("2"), result("r")])).toEqual([])
    expect(finishedTurns([user("1"), tools("t1", call("a")), result("r1"), user("3"), tools("t2", call("b"))]).map((t) => t.at)).toEqual(["t1"])
  })

  it("keeps a message sent while the agent worked in its turn, and starts a new one at the next", () => {
    const turns = finishedTurns([
      user("1"),
      tools("t1", call("a")),
      user("2", true),
      tools("t2", call("b")),
      result("r1"),
      user("3"),
      tools("t3", call("c")),
      result("r2"),
    ])
    expect(turns.map((t) => [t.at, t.calls])).toEqual([
      ["t1", ["a", "b"]],
      ["t3", ["c"]],
    ])
  })

  it("marks a turn whose step waited for approval, failed or was refused", () => {
    const [waited] = finishedTurns([user("1"), tools("t1", call("a")), prompt("p"), result("r")])
    expect([waited?.waited, waited?.failed, [...(waited?.folded ?? [])]]).toEqual([true, false, ["t1", "p", "r"]])
    expect([...(finishedTurns([user("1"), tools("t1", call("a")), prompt("p", { status: "pending" }), result("r")])[0]?.folded ?? [])]).toEqual(["t1", "r"])
    const [failed] = finishedTurns([user("1"), tools("t1", call("a"), call("b", true)), result("r")])
    expect([failed?.waited, failed?.failed]).toEqual([false, true])
    const [refused] = finishedTurns([user("1"), tools("t1", call("a")), prompt("p", { status: "denied" }), result("r")])
    expect([refused?.waited, refused?.failed]).toEqual([true, true])
    const [asked] = finishedTurns([
      user("1"),
      tools("t1", call("a")),
      prompt("p", { tool_name: "ExitPlanMode" }),
      prompt("q", { kind: "project" }),
      result("r"),
    ])
    expect(asked?.waited).toBe(false)
  })

  it("says how long a turn worked only between 1 s and 12 h", () => {
    expect([worked(130_000), worked(999), worked(12 * 3600_000), worked(undefined)]).toEqual([130_000, null, null, null])
  })

  it("folds a learning thread's reasoning, and its turn still going (HE-130)", () => {
    const items = [user("1"), thinking("k1"), tools("t1", call("a")), text("2"), result("r1"), user("3"), thinking("k2"), tools("t2", call("b"))]
    expect(finishedTurns(items).map((t) => [t.at, [...t.folded]])).toEqual([["t1", ["t1", "r1"]]])
    const [done, going, ...rest] = finishedTurns(items, true)
    expect(rest).toEqual([])
    expect([done?.at, [...(done?.folded ?? [])], done?.result?.duration_ms]).toEqual(["k1", ["k1", "t1", "r1"], 130_000])
    expect([going?.at, [...(going?.folded ?? [])], going?.result, going?.calls]).toEqual(["k2", ["k2", "t2"], null, ["b"]])
    expect(finishedTurns([user("1"), thinking("k"), text("2"), result("r")], true).map((t) => t.at)).toEqual(["k"])
    expect(finishedTurns([user("1"), text("2"), result("r")], true)).toEqual([])
  })
})
