#!/usr/bin/env node
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"
import { BOOT_API } from "../src/shared/versions.ts"

const dist = fileURLToPath(new URL("../dist/", import.meta.url))
const installed: unknown = createRequire(import.meta.url)("electron/package.json")
const electron = typeof installed === "object" && installed !== null && "version" in installed ? String(installed.version) : ""

console.log(
  JSON.stringify(
    process.argv.includes("--shell-json")
      ? { electron, boot: BOOT_API }
      : {
          shell: createHash("sha256")
            .update("boot.cjs")
            .update(readFileSync(`${dist}boot.cjs`))
            .update(electron)
            .digest("hex"),
          electron,
        },
  ),
)
