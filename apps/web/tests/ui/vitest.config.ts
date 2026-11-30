import { availableParallelism } from "node:os"
import { defineConfig } from "vite-plus"

// The browser checks (`pnpm test:ui`, which builds the UI first): each file starts a test server of its own and a
// Chromium on it (see harness.mjs), HUNTAWAY_UI_TEST_JOBS files at a time (by default 8, or half the CPUs where that's
// more: they mostly wait on their pages). `-- --shard=2/3` runs a third of them, as CI does. HUNTAWAY_UI_TEST_FILES
// (file names, comma-separated) runs those files only, exactly (a name on the command line is a filter, which also
// takes the files it's the end of: sets.test.mjs takes workflowPresets.test.mjs), as a pairing's CI job does with
// tests/parity/pairings.json's list.
const slower = Math.max(1, (Number(process.env["HUNTAWAY_UI_STEP_TIMEOUT"]) || 5000) / 5000)

export default defineConfig({
  test: {
    root: import.meta.dirname,
    include: process.env["HUNTAWAY_UI_TEST_FILES"]?.split(",").filter(Boolean) ?? ["*.test.mjs"],
    pool: "forks",
    maxWorkers: Number(process.env["HUNTAWAY_UI_TEST_JOBS"]) || Math.max(8, Math.floor(availableParallelism() / 2)),
    // Two minutes at 5s a step (scripts/ui-check.mjs's), longer as HUNTAWAY_UI_STEP_TIMEOUT makes each step (CI's GPUI
    // pairings, where the page renders WebGPU in software).
    testTimeout: 120_000 * slower,
    hookTimeout: 120_000 * slower,
  },
})
