import { existsSync, readFileSync } from "node:fs"
import { resolve } from "node:path"
import { fileURLToPath } from "node:url"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig, type Plugin } from "vite-plus"
import { precompress } from "../../scripts/precompress.ts"

// Where `vp dev` sends `/api` (the RPC websocket too): $HUNTAWAY_SERVER, else the test server last started from this
// worktree (`scripts/test-server.sh` links `.huntaway-test-env` at the top to its env file), else the new server's default.
const testEnv = new URL("../../.huntaway-test-env", import.meta.url)
const lastTestServer = existsSync(testEnv) ? /HUNTAWAY_TEST_URL=['"]?([^'"\s]+)/.exec(readFileSync(testEnv, "utf8"))?.[1] : undefined
const server = process.env["HUNTAWAY_SERVER"] ?? lastTestServer ?? "http://127.0.0.1:7879"

/** The build's `.br` and `.gz` files (scripts/precompress.ts), once it has written the rest. */
function precompressed(): Plugin {
  let outDir = "dist"
  return {
    name: "huntaway:precompress",
    apply: "build",
    configResolved(config) {
      outDir = resolve(config.root, config.build.outDir)
    },
    async closeBundle() {
      if (existsSync(outDir)) await precompress(outDir)
    },
  }
}

// HE-137: Monaco's own client for language servers. The package exports it only from its whole-editor entry (every
// language and its workers with it), so the guide's editors import the module itself, by this name.
const monacoLspClient = fileURLToPath(new URL("./node_modules/monaco-editor/esm/external/monaco-lsp-client/out/index.js", import.meta.url))

export default defineConfig({
  plugins: [react(), tailwindcss(), precompressed()],
  base: "/",
  resolve: { alias: { "monaco-lsp-client": monacoLspClient } },
  worker: { format: "es" },
  server: {
    proxy: {
      "/api": { target: server, ws: true, changeOrigin: true },
    },
  },
  // `pnpm test` runs the unit tests (tests/unit, in Node). The whole-app checks against a test server (tests/ui) have a
  // config of their own (`pnpm test:ui`).
  test: {
    name: "web",
    include: ["tests/unit/**/*.test.ts"],
  },
})
