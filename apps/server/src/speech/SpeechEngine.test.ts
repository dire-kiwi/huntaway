import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Layer } from "effect"
import { Digest } from "effect/crypto"
import { Base64 } from "effect/encoding"
import { TestPlatform } from "@huntaway/testing"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { SpeechEngine } from "./SpeechEngine.ts"

const TestEngine = SpeechEngine.layer.pipe(Layer.provideMerge(TestPlatform()))

describe("the speech engine", () => {
  it.live(
    "runs in its own process, answers sequential requests, and drops interrupted ones cleanly",
    () =>
      Effect.gen(function* () {
        const [engine, fs, digest, dir] = [yield* SpeechEngine, yield* FileSystem.FileSystem, yield* Digest.Digest, (yield* ServerConfig).dataDir]
        const file = `${dir}/model.gguf`
        const bytes = new TextEncoder().encode("not really a model")
        yield* fs.writeFile(file, bytes).pipe(Effect.orDie)
        assert.strictEqual(yield* engine.sha256(file), yield* digest.digestHex(Digest.sha256, bytes))
        const pcm = Base64.encode(new Uint8Array(320))
        assert.include((yield* Effect.flip(engine.transcribe(`${file}.none`, pcm))).reason, "not found")
        assert.isNotEmpty((yield* Effect.flip(engine.transcribe(file, pcm))).reason)
        assert.strictEqual((yield* engine.sha256(file)).length, 64)

        yield* fs.writeFile(`${dir}/big.gguf`, new Uint8Array(0)).pipe(Effect.orDie)
        yield* fs.truncate(`${dir}/big.gguf`, 2_000_000_000).pipe(Effect.orDie)
        const small = new TextEncoder().encode("small")
        yield* fs.writeFile(`${dir}/small.gguf`, small).pipe(Effect.orDie)
        const want = yield* digest.digestHex(Digest.sha256, small)
        assert.strictEqual(yield* engine.sha256(`${dir}/small.gguf`), want)
        yield* Fiber.interrupt(yield* Effect.forkChild(engine.sha256(`${dir}/big.gguf`), { startImmediately: true }))
        assert.deepStrictEqual([yield* engine.sha256(`${dir}/small.gguf`), yield* engine.sha256(`${dir}/small.gguf`)], [want, want])
      }).pipe(Effect.provide(TestEngine)),
    60_000,
  )
})
