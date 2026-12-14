import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Result } from "effect"
import { AgentConfigId, Timestamp } from "@huntaway/contracts"
import { tempDir, TestPlatform } from "@huntaway/testing"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { AcpQueries } from "./AcpQueries.ts"
import { CodexQueries } from "./CodexQueries.ts"
import { TitleModel } from "./TitleModel.ts"

const baseCfg: AgentConfigRow = {
  id: AgentConfigId.make("c"),
  name: "c",
  config_dir: "~/.claude-work",
  agent: "claude",
  command: null,
  show_usage: false,
  restart_window: false,
  api_url: null,
  has_api_key: false,
  has_management_key: false,
  created_at: Timestamp.make("2026-11-12T00:00:00.000Z"),
}
const cfg = (fields: Partial<AgentConfigRow> = {}): AgentConfigRow => ({ ...baseCfg, ...fields })

const withClaude = (out: string, code = 0) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const dir = yield* tempDir
    const bin = `${dir}/claude`
    const sh = `#!/bin/sh\n{ for a in "$@"; do printf '%s\\n' "[$a]"; done; echo "cwd=$(pwd)"; echo "dir=$CLAUDE_CONFIG_DIR"; echo "in=$(cat)"; } > ${dir}/seen\nprintf '%s' '${out}'\nexit ${code}\n`
    yield* fs.writeFileString(bin, sh).pipe(Effect.andThen(fs.chmod(bin, 0o755)), Effect.orDie)
    return dir
  })

const ask = (dir: string, config: AgentConfigRow | null) =>
  Effect.flatMap(TitleModel, (m) => m.ask(config, "the system prompt", "<task>\nx\n</task>")).pipe(
    Effect.provide(
      TitleModel.layer.pipe(
        Layer.provideMerge(AcpQueries.layerTest),
        Layer.provideMerge(CodexQueries.layerTest),
        Layer.provideMerge(AgentConfigRepo.layer),
        Layer.provideMerge(TestPlatform({ claudeBin: `${dir}/claude` })),
      ),
    ),
  )

describe("TitleModel", () => {
  it.live("calls claude -p with expected flags/env, handles errors, Codex, and ACP (HE-168)", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const okDir = yield* withClaude(
        '{"type":"result","is_error":false,"result":"Fix login.","modelUsage":{"claude-haiku-5-5":{"inputTokens":2,"outputTokens":7,"costUSD":0.0002}}}',
      )
      const ok = yield* ask(okDir, cfg())
      assert.deepStrictEqual([ok.reply, ok.spent?.models["claude-haiku-5-5"]?.output], [Result.succeed("Fix login."), 7])
      const seen = (yield* fs.readFileString(`${okDir}/seen`).pipe(Effect.orDie)).split("\n")
      const flags =
        "[-p] [--model] [haiku] [--output-format] [json] [--tools] [] [--strict-mcp-config] [--no-session-persistence] [--disable-slash-commands] [--system-prompt]".split(
          " ",
        )
      assert.deepStrictEqual(seen.slice(0, 12), [...flags, "[the system prompt]"])
      assert.isTrue(seen[12]?.startsWith("cwd=") === true && !seen[12].includes(okDir), seen[12])
      assert.isTrue(seen[13]?.startsWith("dir=") === true && seen[13].endsWith("/.claude-work"), seen[13])
      assert.strictEqual(seen[14], "in=<task>")

      const failed = yield* ask(yield* withClaude('{"type":"result","is_error":true,"result":"Not logged in","modelUsage":{}}'), null)
      assert.deepStrictEqual([failed.reply, failed.spent !== null], [Result.fail("claude failed: Not logged in"), true])
      const exited = yield* ask(yield* withClaude("nope", 3), null)
      assert.deepStrictEqual([exited.reply, exited.spent], [Result.fail("claude exited with exit status: 3: "), null])
      const notRes = yield* withClaude('{"type":"assistant"}')
      assert.deepStrictEqual((yield* ask(notRes, null)).reply, Result.fail("claude's reply isn't a result"))
      assert.isTrue(Result.isFailure((yield* ask(notRes, cfg({ agent: "codex" }))).reply))

      const acpDir = yield* withClaude('{"type":"result","is_error":false,"result":"From Claude."}')
      const acp = yield* ask(acpDir, cfg({ agent: "acp", config_dir: "~/.gemini-work" }))
      assert.deepStrictEqual(acp.reply, Result.fail("no ACP titles in tests"))
      assert.isFalse(yield* fs.exists(`${acpDir}/seen`).pipe(Effect.orDie))
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )
})
