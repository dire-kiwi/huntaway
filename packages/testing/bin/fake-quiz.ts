// A learning thread's quiz for fake-claude (HE-128; fake-claude.ts says when): it sets objectives, asks, marks and
// finishes with the board's learning tools, reading where the subject is with `learning_get` every turn, so a
// whole-server test (or someone trying the web) can take a subject from new to known. A file of its own so fake-claude
// stays under the size limit.
//
// A turn whose prompt contains "fake-quiz" (a subject whose scope says it: the thread's start message quotes it), or
// that is an answer from a question's card ("Q3, my answer: …", "Q3: I don't know."):
// - with no objectives yet, it registers two core ones: O1 (Pick, Predict) and O2 (Read, Write);
// - an open question that was answered is marked: wrong for "I don't know" or an answer containing "fake-wrong", else
//   correct; a hint asked for is given with `quiz_hint` ("fake hint for Q<n>"), which opens the card again;
// - "fake-quiz-stop" ends the sitting (`learning_finish` paused);
// - known by the rule, it finishes the subject; every core objective solid, it asks the final task; otherwise it asks
//   about the first objective not solid that the last question wasn't on, of an applied kind while it needs one, else of
//   a kind it hasn't an answer of.

/** A board tool's call: its result's text, and whether it was an error. */
export type CallTool = (name: string, args: unknown) => Promise<{ readonly text: string; readonly error: boolean }>

type Json = Record<string, unknown>
const isObject = (v: unknown): v is Json => typeof v === "object" && v !== null && !Array.isArray(v)
const list = (v: unknown): ReadonlyArray<unknown> => (Array.isArray(v) ? v : [])
const strings = (v: unknown): ReadonlyArray<string> => list(v).filter((x): x is string => typeof x === "string")

const APPLIED: ReadonlySet<string> = new Set(["predict", "fix", "write"])

/** Whether a prompt is the fake quiz's. */
export const isFakeQuiz = (text: string): boolean => text.includes("fake-quiz") || /^Q\d+(, my answer|: I don't know|: a hint)/.test(text.trim())

const brief = async (call: CallTool): Promise<Json | null> => {
  const got = await call("learning_get", {})
  if (got.error) return null
  try {
    const v: unknown = JSON.parse(got.text)
    return isObject(v) ? v : null
  } catch {
    return null
  }
}

/** The question to ask next, by what `learning_get` says. */
const next = (b: Json): Json | null => {
  const objectives = list(b["objectives"]).filter(isObject)
  const live = objectives.filter((o) => o["retired"] !== true && o["core"] === true)
  if (live.length === 0) return null
  const last = list(b["questions"]).findLast(isObject)
  const lastOn = strings(last?.["objectives"])
  const shaky = live.filter((o) => o["level"] !== "solid")
  if (shaky.length === 0) {
    return { kind: "write", final: true, prompt: "fake-quiz: the final task. Write a machine across every objective.", expected: "A machine that passes" }
  }
  const o = shaky.find((x) => !lastOn.includes(String(x["id"]))) ?? shaky[0]
  if (o === undefined) return null
  const kinds = strings(o["kinds"])
  const needs = isObject(o["needs"]) ? o["needs"] : {}
  const otherThan = strings(needs["other_than"])
  const kind = (needs["applied"] === true ? kinds.find((k) => APPLIED.has(k)) : undefined) ?? kinds.find((k) => !otherThan.includes(k)) ?? kinds[0] ?? "read"
  const id = String(o["id"])
  return {
    objectives: [id],
    kind,
    prompt: `fake-quiz: a ${kind} question on ${id}.`,
    expected: `The ${kind} answer for ${id}`,
    ...(kind === "pick" ? { options: ["Idle", "Checkout", "Done"] } : {}),
    ...(kind === "write" || kind === "fix" ? { starter: "machine Fake {}", language: "roadbook", check: "roadbook check" } : {}),
  }
}

/** One turn of the fake quiz; what it said, for its reply. */
export const fakeQuiz = async (text: string, call: CallTool): Promise<string> => {
  let b = await brief(call)
  if (b === null) return "fake-quiz: no learning subject here"
  if (list(b["objectives"]).length === 0) {
    await call("learning_set", {
      objectives: [
        { id: "O1", text: "Say which state a chart ends in", kinds: ["pick", "predict"], check: "roadbook run" },
        { id: "O2", text: "Write a machine that passes roadbook check", kinds: ["read", "write"], check: "roadbook check" },
      ],
    })
    b = await brief(call)
    if (b === null) return "fake-quiz: the subject went away"
  }
  const open = typeof b["open"] === "string" ? b["open"] : null
  if (open !== null && text.includes("a hint, please")) {
    const hinted = await call("quiz_hint", { hint: `fake hint for ${open}` })
    return hinted.error ? `fake-quiz: no hint: ${hinted.text}` : `fake-quiz: a hint for ${open}`
  }
  if (open !== null && !text.includes("fake-quiz-stop") && !text.includes("Start the subject")) {
    const wrong = text.includes("I don't know") || text.includes("fake-wrong")
    await call("quiz_mark", { mark: wrong ? "wrong" : "correct", feedback: wrong ? "fake: not that (spec.md:1)" : "fake: right (spec.md:1)" })
    b = await brief(call)
    if (b === null) return "fake-quiz: the subject went away"
  }
  if (text.includes("fake-quiz-stop")) {
    await call("learning_finish", { paused: true, summary: "fake-quiz: stopped for now" })
    return "fake-quiz: paused"
  }
  const rule = isObject(b["rule"]) ? b["rule"] : {}
  if (rule["known"] === true) {
    const done = await call("learning_finish", { summary: "fake-quiz: the user knows the subject" })
    return done.error ? `fake-quiz: not finished: ${done.text}` : "fake-quiz: known"
  }
  const ask = next(b)
  if (ask === null) return "fake-quiz: nothing to ask"
  const asked = await call("quiz_ask", ask)
  return asked.error ? `fake-quiz: not asked: ${asked.text}` : `fake-quiz: asked ${String(ask["kind"])}`
}
