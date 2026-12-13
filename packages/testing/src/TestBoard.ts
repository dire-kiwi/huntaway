import * as NodeServices from "@effect/platform-node/NodeServices"
import { Context, Effect, FileSystem, Layer, Option, Scope } from "effect"
import { AcpQueries } from "huntaway-server/src/agents/AcpQueries.ts"
import { CodexQueries } from "huntaway-server/src/agents/CodexQueries.ts"
import { TitleModel } from "huntaway-server/src/agents/TitleModel.ts"
import { WindowPrompt } from "huntaway-server/src/agents/WindowPrompt.ts"
import { areasLayer, platformLayer } from "huntaway-server/src/Main.ts"
import { Db } from "huntaway-server/src/platform/Db.ts"
import { ServerConfig } from "huntaway-server/src/platform/ServerConfig.ts"
import type { ServerConfigShape } from "huntaway-server/src/platform/ServerConfig.ts"
import { InstalledPlugins } from "huntaway-server/src/plugins/InstalledPlugins.ts"
import type { Plugin } from "@huntaway/plugin"

export class TestFolders extends Context.Service<TestFolders, Scope.Scope>()("@huntaway/testing/TestBoard/TestFolders") {
  static readonly layer = Layer.effect(TestFolders, Effect.scope)
}

export const tempDir = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem
  const make = fs.makeTempDirectoryScoped({ prefix: "huntaway-test-" })
  const board = yield* Effect.serviceOption(TestFolders)
  return yield* Option.isSome(board) ? Scope.provide(board.value)(make) : make
}).pipe(Effect.orDie)

export const testConfig = (overrides: Partial<ServerConfigShape> = {}) =>
  Layer.unwrap(Effect.map(tempDir, (dataDir) => ServerConfig.layerTest({ dataDir, ...overrides })))

export const TestPlatform = (overrides: Partial<ServerConfigShape> = {}) =>
  platformLayer(Db.layerMemory).pipe(Layer.provideMerge(testConfig(overrides)), Layer.provideMerge(NodeServices.layer), Layer.provideMerge(TestFolders.layer))

export const TestBoard = (overrides: Partial<ServerConfigShape> = {}, plugins: ReadonlyArray<Plugin> = []) =>
  areasLayer(
    { titles: TitleModel.layerScripted, window: WindowPrompt.layerNone, codex: CodexQueries.layerTest, acp: AcpQueries.layerTest },
    InstalledPlugins.layer(plugins),
  ).pipe(Layer.provideMerge(TestPlatform(overrides)))
