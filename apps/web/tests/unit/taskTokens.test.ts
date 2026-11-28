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

// HE-124: the new task dialog's `/output-style <name>`, one token, beside the other `/` words.

const vocab = { "/": ["plan", "scratch"], [STYLE_PREFIX]: ["default", "Explanatory", "Concise"] }

/** The style a text names, as the dialog takes it (`styleVocab`, with the built-in ones), and the text without it. */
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

/** What picking Concise makes of `typed` with the caret at `caret`, once the completion is checked to end at `end`. */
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
    expect(lastValue(tokens, STYLE_PREFIX)).toBe("Explanatory")
    expect(lastValue(tokens, "/")).toBe("plan")
    expect(stripTokens(text, tokens)).toBe("Fix the login")
  })

  it("is no style without a name on its line, nor in code", () => {
    expect(findTokens("/output-style\nConcise").map((t) => [t.prefix, t.word])).toEqual([["/", "output-style"]])
    expect(findTokens("`/output-style Concise`")).toEqual([])
  })

  it("takes a name it doesn't know only in quotes: a word after it is text", () => {
    expect(style("Explain how /output-style works")).toEqual([undefined, "Explain how /output-style works"])
    expect(style("Make /output-style work in the composer")).toEqual([undefined, "Make /output-style work in the composer"])
    expect(style("/output-style explantory fix it")).toEqual([undefined, "/output-style explantory fix it"])
    expect(style('/output-style "Terse" fix it')).toEqual(["Terse", "fix it"])
    expect(style("/output-style concise fix it")).toEqual(["Concise", "fix it"])
  })

  it("takes a plugin's style, and a name with spaces in quotes", () => {
    expect(style("Fix the bug /output-style my-plugin:Pirate please")).toEqual(["my-plugin:Pirate", "Fix the bug please"])
    expect(style('/output-style "Code Review" fix the login page')).toEqual(["Code Review", "fix the login page"])
    // A trailing colon isn't part of a name, nor is what an unclosed quote is followed by.
    expect(style("/output-style terse: fix it")).toEqual([undefined, "/output-style terse: fix it"])
    expect(style('/output-style "Code Review fix it')).toEqual([undefined, '/output-style "Code Review fix it'])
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
    // Nor is anything in a quoted name a token.
    expect(read('/output-style "see in:TES" x')[0]).toEqual([[STYLE_PREFIX, "see in:TES"]])
  })

  it("lists the styles once the command is typed, and puts the one picked in", () => {
    const text = "Do it /output-style Con"
    const at = completionAt(text, text.length)
    expect(at).toEqual({ prefix: STYLE_PREFIX, query: "Con", start: 6, end: text.length })
    expect(at && insertCompletion(text, at, STYLE_PREFIX, "Concise")).toEqual({ text: "Do it /output-style Concise ", caret: 28 })
    // `/output-style` itself is a `/` word, which once picked opens the styles' list.
    expect(completionAt("/output", 7)).toEqual({ prefix: "/", query: "output", start: 0, end: 7 })
    expect(completionAt("/output-style ", 14)).toEqual({ prefix: STYLE_PREFIX, query: "", start: 0, end: 14 })
    // A plugin's, and one in quotes, which a name with a space is put in.
    expect(completionAt("/output-style my-plugin:Pi", 26)).toEqual({ prefix: STYLE_PREFIX, query: "my-plugin:Pi", start: 0, end: 26 })
    const quoted = '/output-style "Code R"'
    expect(completionAt(quoted, 21)).toEqual({ prefix: STYLE_PREFIX, query: "Code R", start: 0, end: 22 })
    expect(insertCompletion(quoted, { start: 0, end: 22 }, STYLE_PREFIX, "Code Review").text).toBe('/output-style "Code Review" ')
    expect(insertCompletion("/output-style my", { start: 0, end: 16 }, STYLE_PREFIX, "my-plugin:Pirate").text).toBe("/output-style my-plugin:Pirate ")
    // Only the name being typed is replaced: not a word after it with nothing typed yet, nor, in a quote not closed
    // yet, what follows.
    expect(keeps("fix /output-style the bug", 18, 18)).toBe("fix /output-style Concise the bug")
    expect(keeps('/output-style "fix the login page', 15, 15)).toBe("/output-style Concise fix the login page")
    expect(keeps('/output-style "Co fix the login page', 17, 17)).toBe("/output-style Concise fix the login page")
    expect(keeps("/output-style Co fix", 15, 16)).toBe("/output-style Concise fix")
    // Nor up to a quote further on that doesn't end the name.
    expect(keeps('/output-style "Fix the "Save" button', 15, 15)).toBe('/output-style Concise Fix the "Save" button')
    expect(keeps('/output-style "Co fix the "login" page', 17, 17)).toBe('/output-style Concise fix the "login" page')
    // One that does is replaced, quotes and all.
    expect(keeps('/output-style "Co R" fix', 17, 20)).toBe("/output-style Concise fix")
    // `in:` after it is where the task goes, not a style.
    expect(completionAt("/output-style in:", 17)?.prefix).toBe("in:")
  })
})
