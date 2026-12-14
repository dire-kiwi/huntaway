import { describe, expect, it } from "@effect/vitest"
import { BUILT_IN_OUTPUT_STYLES } from "@huntaway/shared"
import {
  completionAt,
  findTokens,
  insertCompletion,
  lastValue,
  resolveTokens,
  STYLE_PREFIX,
  stripTokens,
  styleVocab,
} from "../../src/components/layout/taskTokens"

const vocab = { "/": ["plan", "scratch"], [STYLE_PREFIX]: ["default", "Explanatory", "Concise"] }
const style = (text: string) => {
  const found = findTokens(text)
  const tokens = resolveTokens(found, {
    [STYLE_PREFIX]: styleVocab(
      found,
      BUILT_IN_OUTPUT_STYLES.map((s) => s.name),
    ),
  })
  return [lastValue(tokens, STYLE_PREFIX), stripTokens(text, tokens)]
}
const keeps = (typed: string, caret: number, end: number) => {
  const c = completionAt(typed, caret)
  expect(c?.end).toBe(end)
  return c && insertCompletion(typed, c, STYLE_PREFIX, "Concise").text
}

describe("/output-style in a new task's description", () => {
  it("is one token, the name its value in Claude Code's spelling", () => {
    const text = "Fix the login /output-style explanatory /plan"
    const tokens = resolveTokens(findTokens(text), vocab)
    expect(tokens.map((t) => [t.prefix, t.word, t.value])).toEqual([
      [STYLE_PREFIX, "explanatory", "Explanatory"],
      ["/", "plan", "plan"],
    ])
    expect([lastValue(tokens, STYLE_PREFIX), lastValue(tokens, "/"), stripTokens(text, tokens)]).toEqual(["Explanatory", "plan", "Fix the login"])
  })

  it("is no style without a name on its line, nor in code", () => {
    expect(findTokens("/output-style\nConcise").map((t) => [t.prefix, t.word])).toEqual([["/", "output-style"]])
    expect(findTokens("`/output-style Concise`")).toEqual([])
  })

  it("takes a name it doesn't know only in quotes: a word after it is text", () => {
    for (const [input, want] of [
      ["Explain how /output-style works", [undefined, "Explain how /output-style works"]],
      ["Make /output-style work in the composer", [undefined, "Make /output-style work in the composer"]],
      ["/output-style explantory fix it", [undefined, "/output-style explantory fix it"]],
      ['/output-style "Terse" fix it', ["Terse", "fix it"]],
      ["/output-style concise fix it", ["Concise", "fix it"]],
    ] as const)
      expect(style(input)).toEqual(want)
  })

  it("takes a plugin's style, and a name with spaces in quotes", () => {
    for (const [input, want] of [
      ["Fix the bug /output-style my-plugin:Pirate please", ["my-plugin:Pirate", "Fix the bug please"]],
      ['/output-style "Code Review" fix the login page', ["Code Review", "fix the login page"]],
      ["/output-style terse: fix it", [undefined, "/output-style terse: fix it"]],
      ['/output-style "Code Review fix it', [undefined, '/output-style "Code Review fix it']],
    ] as const)
      expect(style(input)).toEqual(want)
  })

  it("is no style when another token follows it, which stays one", () => {
    const vocab2 = { "in:": ["TES"], "from:": ["main"], [STYLE_PREFIX]: ["in", "from", "Concise"] }
    const read = (text: string) => {
      const tokens = resolveTokens(findTokens(text), vocab2)
      return [tokens.map((t) => [t.prefix, t.word]), stripTokens(text, tokens)]
    }
    expect(read("/output-style in:TES do it")).toEqual([
      [
        ["/", "output-style"],
        ["in:", "TES"],
      ],
      "/output-style do it",
    ])
    expect(read("see /output-style from:main")).toEqual([
      [
        ["/", "output-style"],
        ["from:", "main"],
      ],
      "see /output-style",
    ])
    expect(read('/output-style "see in:TES" x')[0]).toEqual([[STYLE_PREFIX, "see in:TES"]])
  })

  it("lists the styles once the command is typed, and puts the one picked in", () => {
    const text = "Do it /output-style Con"
    const at = completionAt(text, text.length)
    expect(at).toEqual({ prefix: STYLE_PREFIX, query: "Con", start: 6, end: text.length })
    expect(at && insertCompletion(text, at, STYLE_PREFIX, "Concise")).toEqual({ text: "Do it /output-style Concise ", caret: 28 })
    expect(completionAt("/output", 7)).toEqual({ prefix: "/", query: "output", start: 0, end: 7 })
    expect(completionAt("/output-style ", 14)).toEqual({ prefix: STYLE_PREFIX, query: "", start: 0, end: 14 })
    expect(completionAt("/output-style my-plugin:Pi", 26)).toEqual({ prefix: STYLE_PREFIX, query: "my-plugin:Pi", start: 0, end: 26 })
    const quoted = '/output-style "Code R"'
    expect(completionAt(quoted, 21)).toEqual({ prefix: STYLE_PREFIX, query: "Code R", start: 0, end: 22 })
    expect(insertCompletion(quoted, { start: 0, end: 22 }, STYLE_PREFIX, "Code Review").text).toBe('/output-style "Code Review" ')
    expect(insertCompletion("/output-style my", { start: 0, end: 16 }, STYLE_PREFIX, "my-plugin:Pirate").text).toBe("/output-style my-plugin:Pirate ")
    for (const [typed, caret, end, want] of [
      ["fix /output-style the bug", 18, 18, "fix /output-style Concise the bug"],
      ['/output-style "fix the login page', 15, 15, "/output-style Concise fix the login page"],
      ['/output-style "Co fix the login page', 17, 17, "/output-style Concise fix the login page"],
      ["/output-style Co fix", 15, 16, "/output-style Concise fix"],
      ['/output-style "Fix the "Save" button', 15, 15, '/output-style Concise Fix the "Save" button'],
      ['/output-style "Co fix the "login" page', 17, 17, '/output-style Concise fix the "login" page'],
      ['/output-style "Co R" fix', 17, 20, "/output-style Concise fix"],
    ] as const)
      expect(keeps(typed, caret, end)).toBe(want)
    expect(completionAt("/output-style in:", 17)?.prefix).toBe("in:")
  })
})
