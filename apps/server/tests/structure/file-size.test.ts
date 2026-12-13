import { describe, expect, it } from "vite-plus/test"
import { listFiles, read } from "./sources.ts"

const LIMIT = 1000
const skip = new Set(["node_modules", "dist", "target", "coverage", ".vite", ".vite-temp", "test", "tests", "__tests__", "fixtures", "generated", "public"])

const sources = () => ["apps", "packages", "scripts"].flatMap((dir) => listFiles(dir, skip)).filter((p) => !/\.(?:test|gen)\.[cm]?[jt]sx?$/.test(p))

describe("file size", () => {
  it(`no source file passes ${LIMIT} lines`, () => {
    expect(
      sources().flatMap((path) => {
        const text = read(path)
        const lines = text.split("\n").length - (text.endsWith("\n") ? 1 : 0)
        return lines > LIMIT ? [`${path}:${LIMIT + 1}: ${lines} lines, more than ${LIMIT}: split it`] : []
      }),
    ).toEqual([])
  })
})
