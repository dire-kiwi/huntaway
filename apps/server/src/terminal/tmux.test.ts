import { assert, describe, it } from "@effect/vitest"
import { parseSession, parseSessions, resize, serverArgs, sessionName, size, socketPath, socketProblem, target, tmuxEnv } from "./tmux.ts"

describe("tmux", () => {
  it("computes socket paths, session names, env scrubbing, and size/resize clamping", () => {
    const sock = socketPath("/home/u/.local/share/huntaway-effect/")
    assert.deepStrictEqual([sock, serverArgs(sock), socketProblem(sock)], ["/home/u/.local/share/huntaway-effect/tmux.sock", ["-S", sock], null])
    assert.include(socketProblem(socketPath(`/tmp/${"x".repeat(100)}`)) ?? "", "too long")
    const env = tmuxEnv({ HUNTAWAY_TOKEN: undefined })
    assert.isTrue("TMUX" in env && env["TMUX"] === undefined && "TMUX_PANE" in env && "HUNTAWAY_TOKEN" in env)
    assert.deepStrictEqual([sessionName("t1", null), sessionName("t1", "lg"), target("t1", "lg")], ["ia-t1", "ia-t1~lg", "=ia-t1~lg"])
    assert.deepStrictEqual(["ia-t1~lg", "ia-t1", "work", "ia-"].map(parseSession), [{ task: "t1", tool: "lg" }, { task: "t1", tool: null }, null, null])
    assert.deepStrictEqual(parseSessions("ia-t1 0\nmy session 2\n"), [
      { name: "ia-t1", attached: 0 },
      { name: "my session", attached: 2 },
    ])
    assert.deepStrictEqual([size("120", 80), size("1", 80), size("1001", 80), size("12x", 80), size(undefined, 24)], [120, 80, 80, 80, 24])
    assert.deepStrictEqual([resize(5000, 40), resize(1, 40), resize(80.5, 40), resize(70000, 40)], [{ cols: 1000, rows: 40 }, null, null, null])
  })
})
