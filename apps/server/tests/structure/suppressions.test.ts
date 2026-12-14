import { describe, expect, it } from "vite-plus/test"
import { listFiles, read } from "./sources.ts"

const suppression = /(?:\/\/|\/\*+)\s*(?:@effect-diagnostics|oxlint-disable|eslint-disable)/
const skip = new Set(["node_modules", "dist", "target", "coverage", ".git", ".vite", ".vite-temp", ".cargo", "docs", "rust"])

const suppressions = () =>
  listFiles(".", skip)
    .map((p) => p.slice(2))
    .flatMap((path) =>
      read(path)
        .split("\n")
        .flatMap((text, i) => (suppression.test(text) ? [`${path}:${i + 1}: ${text.trim()}`] : [])),
    )

const listed = () => {
  const lines = read("docs/effect.md").split("\n")
  const start = lines.findIndex((l) => l.trim() === "## Suppressions")
  const end = lines.findIndex((l, i) => i > start && /^#{1,2} /.test(l))
  return lines
    .slice(start + 1, end === -1 ? undefined : end)
    .filter((l) => l.trim().startsWith("|"))
    .slice(1)
    .filter((l) => !/^\|[\s:|-]+\|$/.test(l.trim()))
}

describe("suppressions", () => {
  it("docs/effect.md has a section Suppressions", () => {
    expect(read("docs/effect.md").split("\n")).toContain("## Suppressions")
  })

  it("every lint suppression is listed in docs/effect.md, Suppressions", () => {
    const [rows, found] = [listed(), suppressions()]
    expect(found.length, `docs/effect.md, Suppressions, has ${rows.length} row(s); the sources have:\n${found.join("\n")}\n`).toBe(rows.length)
  })
})
