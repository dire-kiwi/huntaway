import { assert, describe, it } from "@effect/vitest"
import { displayCommand, toolOutput, toolUse } from "./items.ts"

describe("Codex items", () => {
  it("unwraps shell commands", () => {
    const cases: ReadonlyArray<readonly [string, string]> = [
      ["/usr/bin/bash -lc 'ls -la && printf hi > hello.txt'", "ls -la && printf hi > hello.txt"],
      ["/bin/zsh -lc 'echo '\\''hi'\\'''", "echo 'hi'"],
      ['bash -c "make"', "make"],
      [String.raw`/usr/bin/bash -lc "printf 'hi\\n' && git commit -m \"Add it\""`, String.raw`printf 'hi\n' && git commit -m "Add it"`],
      ["git status", "git status"],
      ["python -c 'print(1)'", "python -c 'print(1)'"],
      [`/usr/bin/bash -lc "cat <<'EOF'\n#"'!/bin/sh'"\nEOF"`, "cat <<'EOF'\n#!/bin/sh\nEOF"],
      ["bash -lc 'a' 'b'", "bash -lc 'a' 'b'"],
    ]
    for (const [raw, want] of cases) assert.strictEqual(displayCommand(raw), want)
  })

  it("shows items as tools", () => {
    const cmd = { type: "commandExecution", id: "e1", command: "/usr/bin/bash -lc 'false'", status: "completed", exitCode: 1, aggregatedOutput: "nope\n" }
    const mcp = {
      type: "mcpToolCall",
      server: "huntaway",
      tool: "get_task",
      arguments: { task_id: "IA-1" },
      status: "completed",
      result: { content: [{ type: "text", text: "ok" }] },
    }
    assert.deepStrictEqual(
      [
        toolUse(cmd)?.[0],
        toolOutput(cmd),
        toolUse(mcp)?.[0],
        toolOutput(mcp),
        toolUse({ type: "userMessage" }),
        toolUse({ type: "mcpToolCall", server: "claude.ai Drive", tool: "find" })?.[0],
      ],
      ["Bash", ["nope\n(exit code 1)", true], "mcp__huntaway__get_task", ["ok", false], null, "mcp__claude_ai_Drive__find"],
    )
    assert.deepStrictEqual(toolOutput({ type: "collabAgentToolCall", status: "completed", agentsStates: { a: { status: "running" } } }), [
      '{\n  "a": {\n    "status": "running"\n  }\n}',
      false,
    ])
  })
})
