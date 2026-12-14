import { assert, describe, it } from "@effect/vitest"
import type { Mark, QuestionKind } from "@huntaway/contracts"
import { decide, RULE } from "./decide.ts"
import type { RuleObjective, RuleQuestion } from "./decide.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const is = (a: unknown, b: unknown) => assert.strictEqual(a, b)
const obj = (id: string, o: Partial<RuleObjective> = {}): RuleObjective => ({ id, core: true, kinds: ["read", "pick", "predict"], retired: false, ...o })

type Asked = readonly [QuestionKind, Mark | null, { readonly on?: ReadonlyArray<string>; readonly hinted?: boolean; readonly final?: boolean }?]
const qs = (...asked: ReadonlyArray<Asked>): ReadonlyArray<RuleQuestion> =>
  asked.map(([kind, mark, o], i) => ({
    id: `Q${i + 1}`,
    number: i + 1,
    objectives: o?.on ?? ["O1"],
    kind,
    final: o?.final ?? false,
    mark,
    hinted: o?.hinted ?? false,
  }))

const other: Asked = ["pick", "correct", { on: ["O9"] }]
const rc: Asked = ["read", "correct"]
const pc: Asked = ["predict", "correct"]
const kc: Asked = ["pick", "correct"]
const rw: Asked = ["read", "wrong"]
const one = (list: ReadonlyArray<RuleQuestion>, o: RuleObjective = obj("O1")) => decide([o], list).objectives.get(o.id) ?? assert.fail("no decision")

describe("the rule's numbers", () => {
  it("are the skill's", () => {
    const r = RULE
    eq([r.correct, r.kinds, r.applied, r.apart, r.rest, r.placement.min, r.placement.max, r.final], [2, 2, true, 1, 3, 4, 5, true])
  })
})

describe("an objective's level", () => {
  it("is new until an answer on it is marked, with all of the rule still to do", () => {
    eq(one([]), { level: "new", counting: [], needs: { answers: 2, other_than: [], applied: true } })
    eq([one(qs(["read", null], ["pick", "unanswered"])).level, one(qs(other)).level], ["new", "new"])
  })
  it("is shaky once asked and not solid, saying what it still needs", () => {
    eq(one(qs(rc)), { level: "shaky", counting: ["Q1"], needs: { answers: 1, other_than: ["read"], applied: true } })
    eq(one(qs(rw)), { level: "shaky", counting: [], needs: { answers: 2, other_than: [], applied: true } })
    is(one(qs(["read", "partly"])).level, "shaky")
  })
  it.each([
    ["is solid with two correct answers of two kinds, apart, one of them applied", qs(rc, other, pc), { level: "solid", counting: ["Q1", "Q3"], needs: null }],
    ["moves nothing for a partly right answer", qs(rc, ["predict", "partly"], pc), { level: "solid", counting: ["Q1", "Q3"], needs: null }],
    [
      "isn't solid with two answers of one kind",
      qs(pc, other, pc),
      { level: "shaky", counting: ["Q1", "Q3"], needs: { answers: 1, other_than: ["predict"], applied: false } },
    ],
    [
      "doesn't count a correct answer with a hint",
      qs(rc, other, ["predict", "correct", { hinted: true }]),
      { level: "shaky", counting: ["Q1"], needs: { answers: 1, other_than: ["read"], applied: true } },
    ],
  ] as const)("%s", (_name, list, want) => eq(one(list), want))
  it("isn't solid with the two answers one straight after the other", () => {
    is(one(qs(rc, pc)).level, "shaky")
    is(one(qs(rc, ["pick", "partly", { on: ["O2"] }], pc)).level, "solid")
    eq(one(qs(rc, pc, pc)).counting, ["Q1", "Q3"])
  })
  it("needs an applied answer when the objective lists an applied kind, and not when it lists none", () => {
    const d = one(qs(rc, other, kc))
    eq([d.level, d.needs], ["shaky", { answers: 1, other_than: [], applied: true }])
    is(one(qs(rc, other, kc), obj("O1", { kinds: ["read", "pick", "explain"] })).level, "solid")
  })
  it("goes back to shaky on a wrong answer, and only the answers after it count", () => {
    const solid: ReadonlyArray<Asked> = [rc, other, pc]
    const d = one(qs(...solid, rw))
    const again = one(qs(...solid, ["pick", "wrong"], rc, other, pc))
    eq([d.level, d.counting, again.level, again.counting], ["shaky", [], "solid", ["Q5", "Q7"]])
    eq(one(qs(rc, rw, other, pc)).counting, ["Q4"])
  })
  it("counts a question for every objective it was prepared to test", () => {
    const d = decide([obj("O1"), obj("O2")], qs(["read", "correct", { on: ["O1", "O2"] }], other, ["predict", "correct", { on: ["O1", "O2"] }]))
    eq([d.objectives.get("O1")?.level, d.objectives.get("O2")?.level], ["solid", "solid"])
  })
  it("reads the questions in their order, not the order given", () => is(one(qs(rc, other, pc, rw).toReversed()).level, "shaky"))
  it("follows the numbers: three answers of three kinds when the rule says so", () => {
    const rule = { ...RULE, correct: 3, kinds: 3 }
    const list = qs(rc, other, pc, other, kc)
    const lv = (sub: ReadonlyArray<RuleQuestion>) => decide([obj("O1")], sub, rule).objectives.get("O1")?.level
    eq([lv(list.slice(0, 3)), lv(list)], ["shaky", "solid"])
  })
})

const finalTask = (mark: Mark, hinted = false): Asked => ["write", mark, { on: ["O1", "O2"], final: true, hinted }]

describe("whether a subject is known", () => {
  const objectives = [obj("O1"), obj("O2"), obj("O3", { core: false })]
  const solid: ReadonlyArray<Asked> = [
    ["read", "correct", { on: ["O1"] }],
    ["read", "correct", { on: ["O2"] }],
    ["predict", "correct", { on: ["O1"] }],
    ["predict", "correct", { on: ["O2"] }],
  ]
  it("is known when every core objective is solid and the final task is passed after", () => {
    const d = decide(objectives, qs(...solid, finalTask("correct")))
    eq([d.known, d.final, d.missing, d.counts], [true, "Q5", [], { new: 1, shaky: 0, solid: 2 }])
  })
  it("isn't known before the final task, nor with it failed or hinted", () => {
    const d = decide(objectives, qs(...solid))
    eq(
      [d.known, d.final, decide(objectives, qs(...solid, finalTask("partly"))).known, decide(objectives, qs(...solid, finalTask("correct", true))).known],
      [false, null, false, false],
    )
  })
  it.each([
    [
      "doesn't count a final task passed before every core objective was solid",
      [solid[0] ?? other, solid[1] ?? other, finalTask("correct"), solid[2] ?? other, solid[3] ?? other],
      [false, null, []],
    ],
    [
      "isn't known while a core objective isn't solid, whatever the extra ones are",
      [...solid.slice(0, 3), ["write", "correct", { on: ["O1"], final: true }] as Asked],
      [false, null, ["O2"]],
    ],
    [
      "isn't known once a core objective goes back to shaky after the final task",
      [...solid, finalTask("correct"), ["read", "wrong", { on: ["O2"] }] as Asked],
      [false, "Q5", ["O2"]],
    ],
  ] as const)("%s", (_name, asked, expected) => {
    const d = decide(objectives, qs(...asked))
    eq([d.known, d.final, d.missing], expected)
  })
  it("leaves retired objectives out of the levels and of what's missing", () => {
    const d = decide([...objectives, obj("O4", { retired: true })], qs(...solid, finalTask("correct")))
    eq([d.known, d.counts, d.objectives.get("O4")?.level], [true, { new: 1, shaky: 0, solid: 2 }, "new"])
  })
  it("isn't known with no core objective", () =>
    eq([decide([obj("O1", { core: false })], qs(rc, other, pc, finalTask("correct"))).known, decide([], []).known], [false, false]))
  it("is known without a final task when the rule doesn't ask for one", () => is(decide(objectives, qs(...solid), { ...RULE, final: false }).known, true))
})
