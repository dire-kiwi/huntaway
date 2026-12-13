import { documentGuide, documentsNamed, publishGuide } from "./documentGuide.ts"
import type { DocumentFile } from "./documentGuide.ts"

export const labels = (files: ReadonlyArray<DocumentFile>): string => {
  if (files.length === 0) return ""
  const names = files.map(([l]) => l)
  let s = `\n\nThis task has the label${names.length === 1 ? "" : "s"} ${names.join(", ")} on the board, so besides its other work you make ${documentsNamed(files)}.`
  if (names.includes("plan")) {
    s +=
      " The plan comes first: publish it before you change anything else, and iterate on it with the user. Don't start on the work until the user " +
      "approves the plan and asks you to; then work from it, and keep it up to date as you go (tick off its steps, and note where you strayed from it and why)."
  }
  s += publishGuide(files)
  for (const [label] of files) s += documentGuide(label, false)
  return s
}
