import { labels } from "./labels.ts"

export const planCommand = (file: string, rest: string, told: boolean): string => {
  let s = told
    ? "Make a plan and publish it with the docs server, as your instructions for this task's plan say, and iterate on it with me before you start on the work."
    : labels([["plan", file]]).trimStart()
  s += rest === "" ? "\n\nMake the plan now, for the work this task is about." : `\n\nWhat to plan: ${rest}`
  return s
}
