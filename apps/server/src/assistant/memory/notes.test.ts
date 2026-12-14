import { assert, describe, it } from "@effect/vitest"
import { memory, notesBefore } from "../../prompts/memory.ts"
import type { Note } from "../../prompts/memory.ts"
import { eq, inc, is, noInc } from "../tests/helpers.ts"
import * as N from "./notes.ts"
import { loaded, memoryFile, withWeekday } from "./text.ts"

const INVOICES =
  "---\nname: Invoices\ndescription: How the user bills their clients # and who\nkeywords: [invoice, billing, 'Xero', \"tax return\"]\nmetadata:\n  type: project\n---\n\n# Invoices\n- Sent on the 1st, through Xero.\n"
const note = (rel: string, keywords: ReadonlyArray<string>): Note => ({ rel, name: rel, description: "", type: null, keywords })

describe("notes by topic", () => {
  it("a note's frontmatter is read: its name, description, type and keywords", () => {
    const parsed = N.parseNote("memory/invoices.md", INVOICES) ?? assert.fail("not a note")
    const want = {
      rel: "memory/invoices.md",
      name: "Invoices",
      description: "How the user bills their clients",
      type: "project",
      keywords: ["invoice", "billing", "Xero", "tax return"],
    }
    eq([parsed.note, parsed.body], [want, "# Invoices\n- Sent on the 1st, through Xero.\n"])
  })
  it("keywords may be a list of lines, words split by commas, or triggers; the type may be at the top", () => {
    const lines = N.parseNote("memory/car.md", '---\r\ntype: reference\r\nkeywords:\r\n  - car\r\n  - "Mog\'s vet"\r\n---\r\nbody')
    eq([lines?.note.keywords, lines?.note.type, lines?.note.name], [["car", "Mog's vet"], "reference", "car"])
    const commas = N.parseNote("memory/a.md", "---\ndescription: >\n  Two\n  lines\nkeywords: one, two words\ntriggers: [three, one]\n---\n")
    eq([commas?.note.keywords, commas?.note.description], [["one", "two words", "three"], "Two lines"])
    const nested = N.splitFrontmatter("---\nmetadata:\n  type: user\n  keywords:\n  - a\nname: x\n---\n").fields
    eq([nested?.get("metadata.keywords"), nested?.get("metadata.type"), nested?.get("name")], [["a"], "user", "x"])
  })
  it("a type that isn't one of the four is none", () => {
    for (const t of ["user", "feedback", "project", "reference"]) is(N.parseNote("memory/a.md", `---\nkeywords: a\ntype: ${t}\n---\n`)?.note.type, t)
    assert.isNull(N.parseNote("memory/a.md", "---\nkeywords: a\nmetadata:\n  type: secret\n---\n")?.note.type)
  })
  it("a file without keywords, or without frontmatter, isn't a note", () => {
    const bad = ["# Just notes\n- keywords: a\n", "---\nname: A\ndescription: no keywords\n---\nbody", "---\nkeywords: []\n---\n", "---\nkeywords: [a]\nno end"]
    for (const raw of bad) assert.isNull(N.parseNote("memory/a.md", raw))
    assert.isNull(N.splitFrontmatter("text\n---\nkeywords: a\n---\n").fields)
  })
  it("daily logs aren't notes", () => {
    assert.isTrue(N.isLog("memory/2026-11-16.md") && N.mayBeNote("invoices.md"))
    assert.isFalse(N.isLog("memory/invoices.md") || N.isLog("memory/a/2026-11-16.md") || N.isLog("2026-11-16.md"))
    assert.isFalse(N.mayBeNote("2026-11-16.md") || N.mayBeNote("notes.txt") || N.mayBeNote(".hidden.md"))
  })
  it("a keyword is matched as whole words, in any case", () => {
    const yes = [
      ["Did the INVOICE go out?", "invoice"],
      ["about my tax\n  return", "Tax Return"],
      ["(Xero)", "xero"],
      ["Ein Überweisung", "überweisung"],
      ["three invoices", "invoic*"],
      ["I use C++ daily", "c++"],
    ] as const
    const no = [
      ["the invoices", "invoice"],
      ["reinvoice", "invoice"],
      ["tax season, return it", "tax return"],
      ["reinvoiced", "invoic*"],
      ["anything", "a.y"],
      ["anything", "*"],
    ] as const
    for (const [msg, kw] of yes) assert.isTrue(N.namesKeyword(msg, kw), kw)
    for (const [msg, kw] of no) assert.isFalse(N.namesKeyword(msg, kw), kw)
  })
  it("only the notes a message names a keyword of match", () => {
    const notes = [note("memory/invoices.md", ["invoice", "billing"]), note("memory/car.md", ["car"])]
    const got = [N.notesNamed(notes, "Is billing done?").map((n) => n.rel), N.notesNamed(notes, "Book a table for two"), N.notesNamed(notes, "")]
    eq(got, [["memory/invoices.md"], [], []])
  })
  it("a run's instructions list the notes by path, name and description, not what they say", () => {
    const parsed = N.parseNote("memory/invoices.md", INVOICES) ?? assert.fail("not a note")
    const [, , y, t] = loaded("2026-11-16")
    const none = { _tag: "Missing" } as const
    const base = { dir: "/ws", user: none, memory: none, yesterdayLog: { rel: y, file: none }, todayLog: { rel: t, file: none } }
    const text = memory({ ...base, today: withWeekday("2026-11-16"), notes: [parsed.note] })
    inc(
      text,
      "### Notes by topic",
      "\n- `memory/invoices.md` (project): Invoices — How the user bills their clients",
      "read the note at its path before you answer or act on it: don't go on its line below alone",
    )
    noInc(text, "Sent on the 1st")
    inc(memory({ ...base, today: "", notes: [] }), "There are no notes by topic in `memory/` yet.")
  })
  it("a note put before a message is its body, cut at the cap with a pointer to the rest", () => {
    const parsed = N.parseNote("memory/invoices.md", INVOICES) ?? assert.fail("not a note")
    const text = notesBefore([{ note: parsed.note, file: memoryFile(parsed.body, false, 8000, 16384) }], [note("memory/car.md", ["car"])])
    assert.isTrue(text.startsWith("<memory-notes>\n") && text.endsWith("</memory-notes>\n\n"), text)
    inc(
      text,
      '<memory-file path="memory/invoices.md">\n# Invoices\n- Sent on the 1st, through Xero.\n</memory-file>',
      "aren't loaded here too: `memory/car.md`",
    )
    const cut = notesBefore([{ note: parsed.note, file: memoryFile("x".repeat(9000), false, 8000, 16384) }], [])
    inc(cut, "is 9,000 characters, over the 8,000 that are loaded: read the file for the rest")
    is(notesBefore([], []), "")
  })
})
