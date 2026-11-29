import docs from "@dire-kiwi/docs-huntaway"
import type { Plugin } from "@huntaway/plugin"
import notes from "@huntaway/plugin/example/notes"

// HE-141, R7.13: the plugins the Rust server runs, the TS server's list (apps/server/src/plugins/installed.ts, in its
// order), with the example `notes` plugin on a demo board as Main.ts's `InstalledLive` has it. A plugin added there is
// added here too, and to this package's dependencies at the same tarball URL.

export const installed: ReadonlyArray<Plugin> = [docs]

/** The plugins a server runs: the installed ones, and `notes` on a demo board. */
export const installedFor = (demo: boolean): ReadonlyArray<Plugin> => (demo ? [...installed, notes] : installed)
