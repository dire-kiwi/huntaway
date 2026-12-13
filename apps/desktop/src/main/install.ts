import { Effect, Option, Stream } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { installKind } from "../shared/versions.ts"
import type { DesktopShape } from "./Desktop.ts"

const ownedByPacman = (file: string) =>
  Effect.flatMap(ChildProcessSpawner.ChildProcessSpawner, (spawner) =>
    Effect.map(spawner.exitCode(ChildProcess.make("pacman", ["-Qqo", file], { stdin: "ignore", stdout: "ignore", stderr: "ignore" })), (c) => Number(c) === 0),
  ).pipe(
    Effect.timeoutOrElse({ duration: "5 seconds", orElse: () => Effect.succeed(false) }),
    Effect.orElseSucceed(() => false),
  )

export const installKindOf = Effect.fn("installKind")(function* (desktop: DesktopShape) {
  const resources = desktop.resourcesDir ?? ""
  const owned = desktop.platform === "linux" && resources.startsWith("/opt/") ? yield* ownedByPacman(resources) : false
  return installKind({ platform: desktop.platform, appimage: desktop.appimage, resourcesPath: resources, pacmanOwns: () => owned })
})

const MARK = "__HUNTAWAY_PATH__"

export const serverPath = Effect.fn("serverPath")(function* (desktop: DesktopShape) {
  if (!desktop.isPackaged || desktop.platform === "win32") return desktop.path
  const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
  const found = yield* Effect.scoped(
    Effect.flatMap(
      spawner.spawn(ChildProcess.make(desktop.loginShell, ["-ilc", `printf "\\n${MARK}%s\\n" "$PATH"`], { stdin: "ignore", stderr: "ignore" })),
      (h) =>
        h.stdout.pipe(
          Stream.decodeText(),
          Stream.splitLines,
          Stream.filter((l) => l.startsWith(MARK)),
          Stream.runHead,
        ),
    ),
  ).pipe(
    Effect.timeoutOrElse({ duration: "5 seconds", orElse: () => Effect.succeedNone }),
    Effect.tapError((e) => Effect.logWarning(`couldn't read the login shell's PATH: ${e.message}`)),
    Effect.orElseSucceed(() => Option.none<string>()),
  )
  const dirs = [...Option.match(found, { onNone: () => [], onSome: (line) => line.slice(MARK.length).split(":") }), ...desktop.path.split(":")]
  return [...new Set(dirs.filter(Boolean))].join(":")
})
