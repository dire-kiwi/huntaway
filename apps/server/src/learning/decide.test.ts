import { assert, describe, it } from "@effect/vitest"
import type { Mark, QuestionKind } from "@huntaway/contracts"
import { decide, RULE } from "./decide.ts"
import type { RuleObjective, RuleQuestion } from "./decide.ts"

// The rule for knowing a subject (HE-125's quiz page; skills/learning-quiz/SKILL.md), line by line.

/** A core objective tested by Read, Pick and Predict (an applied kind); `o` changes it. */
const objective = (id: string, o: Partial<RuleObjective> = {}): RuleObjective => ({ id, core: true, kinds: ["read", "pick", "predict"], retired: false, ...o })

/** The subject's questions in order: each `[kind, mark]` on `on` (O1 unless given), numbered from 1. */
type Asked = readonly [QuestionKind, Mark | null, { readonly on?: ReadonlyArray<string>; readonly hinted?: boolean; readonly final?: boolean }?]
const questions = (...asked: ReadonlyArray<Asked>): ReadonlyArray<RuleQuestion> =>
  asked.map(([kind, mark, o], i) => ({
    id: `Q${i + 1}`,
    number: i + 1,
    objectives: o?.on ?? ["O1"],
    kind,
    final: o?.final ?? false,
    mark,
    hinted: o?.hinted ?? false,
  }))

/** Another objective's question, to stand between two of O1's. */
const other: Asked = ["pick", "correct", { on: ["O9"] }]

const one = (qs: ReadonlyArray<RuleQuestion>, o: RuleObjective = objective("O1")) => {
  const d = decide([o], qs).objectives.get(o.id)
  if (d === undefined) throw new Error("no decision")
  return d
}

describe("the rule's numbers", () => {
  it("are the skill's", () => {
    assert.deepStrictEqual(
      [RULE.correct, RULE.kinds, RULE.applied, RULE.apart, RULE.rest, RULE.placement.min, RULE.placement.max, RULE.final],
      [2, 2, true, 1, 3, 4, 5, true],
    )
  })
})

describe("an objective's level", () => {
  it("is new until an answer on it is marked, with all of the rule still to do", () => {
    assert.deepStrictEqual(one([]), { level: "new", counting: [], needs: { answers: 2, other_than: [], applied: true } })
    // An open question, and one closed unanswered (the user stopped), aren't answers.
    assert.strictEqual(one(questions(["read", null], ["pick", "unanswered"])).level, "new")
    // Answers on other objectives don't touch it.
    assert.strictEqual(one(questions(other)).level, "new")
  })

  it("is shaky once asked and not solid, saying what it still needs", () => {
    assert.deepStrictEqual(one(questions(["read", "correct"])), {
      level: "shaky",
      counting: ["Q1"],
      needs: { answers: 1, other_than: ["read"], applied: true },
    })
    assert.deepStrictEqual(one(questions(["read", "wrong"])), { level: "shaky", counting: [], needs: { answers: 2, other_than: [], applied: true } })
    assert.strictEqual(one(questions(["read", "partly"])).level, "shaky")
  })

  it("is solid with two correct answers of two kinds, apart, one of them applied", () => {
    assert.deepStrictEqual(one(questions(["read", "correct"], other, ["predict", "correct"])), { level: "solid", counting: ["Q1", "Q3"], needs: null })
  })

  it("isn't solid with two answers of one kind", () => {
    const d = one(questions(["predict", "correct"], other, ["predict", "correct"]))
    assert.deepStrictEqual([d.level, d.needs], ["shaky", { answers: 1, other_than: ["predict"], applied: false }])
  })

  it("isn't solid with the two answers one straight after the other", () => {
    assert.strictEqual(one(questions(["read", "correct"], ["predict", "correct"])).level, "shaky")
    // Any question between them makes them apart, another objective's too.
    assert.strictEqual(one(questions(["read", "correct"], ["pick", "partly", { on: ["O2"] }], ["predict", "correct"])).level, "solid")
    // A third answer apart from the first makes it.
    assert.deepStrictEqual(one(questions(["read", "correct"], ["predict", "correct"], ["predict", "correct"])).counting, ["Q1", "Q3"])
  })

  it("needs an applied answer when the objective lists an applied kind, and not when it lists none", () => {
    const d = one(questions(["read", "correct"], other, ["pick", "correct"]))
    assert.deepStrictEqual([d.level, d.needs], ["shaky", { answers: 1, other_than: [], applied: true }])
    const unapplied = objective("O1", { kinds: ["read", "pick", "explain"] })
    assert.strictEqual(one(questions(["read", "correct"], other, ["pick", "correct"]), unapplied).level, "solid")
  })

  it("doesn't count a correct answer with a hint", () => {
    const d = one(questions(["read", "correct"], other, ["predict", "correct", { hinted: true }]))
    assert.deepStrictEqual([d.level, d.counting], ["shaky", ["Q1"]])
  })

  it("moves nothing for a partly right answer", () => {
    // It neither counts nor undoes the answer before it.
    assert.deepStrictEqual(one(questions(["read", "correct"], ["predict", "partly"], ["predict", "correct"])), {
      level: "solid",
      counting: ["Q1", "Q3"],
      needs: null,
    })
  })

  it("goes back to shaky on a wrong answer, and only the answers after it count", () => {
    const solid: ReadonlyArray<Asked> = [["read", "correct"], other, ["predict", "correct"]]
    const d = one(questions(...solid, ["read", "wrong"]))
    assert.deepStrictEqual([d.level, d.counting], ["shaky", []])
    // "I don't know" is marked wrong, so it does the same; then two more answers after it make it solid again.
    const again = one(questions(...solid, ["pick", "wrong"], ["read", "correct"], other, ["predict", "correct"]))
    assert.deepStrictEqual([again.level, again.counting], ["solid", ["Q5", "Q7"]])
    // The answers before the wrong one don't count towards it.
    assert.deepStrictEqual(one(questions(["read", "correct"], ["read", "wrong"], other, ["predict", "correct"])).counting, ["Q4"])
  })

  it("counts a question for every objective it was prepared to test", () => {
    const qs = questions(["read", "correct", { on: ["O1", "O2"] }], other, ["predict", "correct", { on: ["O1", "O2"] }])
    const d = decide([objective("O1"), objective("O2")], qs)
    assert.deepStrictEqual([d.objectives.get("O1")?.level, d.objectives.get("O2")?.level], ["solid", "solid"])
  })

  it("reads the questions in their order, not the order given", () => {
    const qs = questions(["read", "correct"], other, ["predict", "correct"], ["read", "wrong"])
    assert.strictEqual(one(qs.toReversed()).level, "shaky")
  })

  it("follows the numbers: three answers of three kinds when the rule says so", () => {
    const rule = { ...RULE, correct: 3, kinds: 3 }
    const qs = questions(["read", "correct"], other, ["predict", "correct"], other, ["pick", "correct"])
    assert.strictEqual(decide([objective("O1")], qs.slice(0, 3), rule).objectives.get("O1")?.level, "shaky")
    assert.strictEqual(decide([objective("O1")], qs, rule).objectives.get("O1")?.level, "solid")
  })
})

/** The final task, across O1 and O2. */
const finalTask = (mark: Mark, hinted = false): Asked => ["write", mark, { on: ["O1", "O2"], final: true, hinted }]

describe("whether a subject is known", () => {
  /** O1 and O2 core, O3 extra: answers that make O1 and O2 solid (Q1 to Q4). */
  const objectives = [objective("O1"), objective("O2"), objective("O3", { core: false })]
  const solid: ReadonlyArray<Asked> = [
    ["read", "correct", { on: ["O1"] }],
    ["read", "correct", { on: ["O2"] }],
    ["predict", "correct", { on: ["O1"] }],
    ["predict", "correct", { on: ["O2"] }],
  ]

  it("is known when every core objective is solid and the final task is passed after", () => {
    const d = decide(objectives, questions(...solid, finalTask("correct")))
    assert.deepStrictEqual([d.known, d.final, d.missing, d.counts], [true, "Q5", [], { new: 1, shaky: 0, solid: 2 }])
  })

  it("isn't known before the final task, nor with it failed or hinted", () => {
    assert.deepStrictEqual([decide(objectives, questions(...solid)).known, decide(objectives, questions(...solid)).final], [false, null])
    assert.isFalse(decide(objectives, questions(...solid, finalTask("partly"))).known)
    assert.isFalse(decide(objectives, questions(...solid, finalTask("correct", true))).known)
  })

  it("doesn't count a final task passed before every core objective was solid", () => {
    const early = questions(solid[0] ?? other, solid[1] ?? other, finalTask("correct"), solid[2] ?? other, solid[3] ?? other)
    const d = decide(objectives, early)
    assert.deepStrictEqual([d.known, d.final, d.missing], [false, null, []])
  })

  it("isn't known while a core objective isn't solid, whatever the extra ones are", () => {
    // O2 has one answer; O3 is extra, and new.
    const d = decide(objectives, questions(...solid.slice(0, 3), ["write", "correct", { on: ["O1"], final: true }]))
    assert.deepStrictEqual([d.known, d.final, d.missing], [false, null, ["O2"]])
  })

  it("isn't known once a core objective goes back to shaky after the final task", () => {
    const d = decide(objectives, questions(...solid, finalTask("correct"), ["read", "wrong", { on: ["O2"] }]))
    assert.deepStrictEqual([d.known, d.final, d.missing], [false, "Q5", ["O2"]])
  })

  it("leaves retired objectives out of the levels and of what's missing", () => {
    const retired = [...objectives, objective("O4", { retired: true })]
    const d = decide(retired, questions(...solid, finalTask("correct")))
    assert.deepStrictEqual([d.known, d.counts], [true, { new: 1, shaky: 0, solid: 2 }])
    assert.strictEqual(d.objectives.get("O4")?.level, "new")
  })

  it("isn't known with no core objective", () => {
    assert.isFalse(decide([objective("O1", { core: false })], questions(["read", "correct"], other, ["predict", "correct"], finalTask("correct"))).known)
    assert.isFalse(decide([], []).known)
  })

  it("is known without a final task when the rule doesn't ask for one", () => {
    assert.isTrue(decide(objectives, questions(...solid), { ...RULE, final: false }).known)
  })
})
