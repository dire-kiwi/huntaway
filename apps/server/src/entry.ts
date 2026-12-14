import { enableCompileCache } from "node:module"
import { tmpdir } from "node:os"
import { join } from "node:path"

enableCompileCache(join(tmpdir(), "node-compile-cache"))

await import("./bin.ts")
