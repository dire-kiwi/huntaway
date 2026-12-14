#!/usr/bin/env node
import { existsSync, statSync } from "node:fs"
import { resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { build } from "electron-builder"
import type { Configuration } from "electron-builder"

const here = fileURLToPath(new URL("..", import.meta.url))
const args = process.argv.slice(2)
const option = (name: string) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined)
const server = resolve(option("--server") ?? process.env["HUNTAWAY_RELEASE_SERVER"] ?? resolve(here, "../../release-server"))

const missing = ["huntaway", "ia-shim", "ui/index.html"].filter((f) => !existsSync(resolve(server, f)) || !statSync(resolve(server, f)).isFile())
if (missing.length > 0) {
  console.error(`dist: ${server} is not a packaged server (no ${missing.join(", ")}); make one with scripts/package-server.sh ${server}`)
  process.exit(2)
}
for (const file of ["boot.cjs", "main.cjs", "preload.cjs"]) {
  if (!existsSync(resolve(here, "dist", file))) {
    console.error(`dist: dist/${file} is missing; build the shell first (vp pack)`)
    process.exit(2)
  }
}

const version = process.env["VERSION"]?.trim()
const config: Configuration = {
  appId: "nz.net.ivan.huntaway-effect",
  productName: "Huntaway Effect",
  files: ["dist/**", "package.json", "!node_modules/**"],
  extraResources: [{ from: server, to: ".", filter: ["**/*"] }],
  artifactName: "huntaway-${version}-${os}-${arch}.${ext}",
  extraMetadata: { desktopName: "huntaway-effect-desktop.desktop", ...(version ? { version } : {}) },
  linux: {
    target: ["AppImage", "pacman"],
    executableName: "huntaway-effect-desktop",
    syncDesktopName: true,
    category: "Development",
    icon: "build/icon.png",
    synopsis: "Kanban board for Claude Code and Codex agents",
    description: "A kanban board for orchestrating Claude Code and Codex agents.",
    maintainer: "Huntaway <https://github.com/dire-kiwi/huntaway>",
  },
  pacman: {
    packageName: "huntaway-effect",
    depends: ["gtk3", "nss", "alsa-lib", "libxss", "libxtst", "libnotify", "libsecret", "at-spi2-core", "xdg-utils", "git"],
    fpm: ["--description", "Kanban board for Claude Code and Codex agents"],
  },
  mac: {
    target: ["dmg", "zip"],
    category: "public.app-category.developer-tools",
    icon: "build/icon.png",
    identity: "-",
    hardenedRuntime: false,
    extendInfo: { NSMicrophoneUsageDescription: "Huntaway records what you dictate into a message, for the board's server to transcribe." },
  },
  directories: { output: "release" },
}

const arch = args.includes("--arm64") ? { arm64: true } : args.includes("--x64") ? { x64: true } : {}
const platform = args.includes("--mac") ? { mac: [] } : args.includes("--linux") ? { linux: [] } : {}
await build({ projectDir: here, config, publish: "never", ...platform, ...arch })
