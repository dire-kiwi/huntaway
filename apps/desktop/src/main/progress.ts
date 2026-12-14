import type { StartupStep } from "@huntaway/contracts"

export interface StartupView {
  readonly step: string
  readonly detail: string | null
  readonly share: number | null
}

export const bytesText = (n: number, scale = n): string =>
  scale >= 1e9 ? `${(n / 1e9).toFixed(1)} GB` : scale >= 1e6 ? `${Math.round(n / 1e6)} MB` : `${Math.round(n / 1e3)} KB`

export const appStep = (step: string, detail: string | null = null): StartupView => ({ step, detail, share: null })

export const serverStep = (step: StartupStep, written: number | null = null): StartupView => {
  const total = step.total ?? 0
  if (step.step === "backup") {
    const done = Math.min(written ?? step.done ?? 0, total)
    return {
      step: "Backing up the database",
      detail: total > 0 ? `${bytesText(done, total)} of ${bytesText(total)}, so that it can go back if the new version is no good` : null,
      share: total > 0 ? done / total : null,
    }
  }
  if (step.step === "migrate") {
    const done = Math.min(step.done ?? 0, total)
    return { step: "Updating the database", detail: total > 0 ? `${Math.min(done + 1, total)} of ${total}` : null, share: total > 0 ? done / total : null }
  }
  return appStep(step.step === "start" ? "Starting the board" : "Starting the server")
}
