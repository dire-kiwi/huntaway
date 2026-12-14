import { Cause, Layer, Logger, References } from "effect"

export const lineLogger = Logger.make<unknown, string>((options) => {
  const annotations = options.fiber.getRef(References.CurrentLogAnnotations)
  const module = typeof annotations["module"] === "string" ? annotations["module"] : "server"
  const parts = Array.isArray(options.message) ? options.message : [options.message]
  const text = parts.map((p) => (typeof p === "string" ? p : String(p))).join(" ")
  const cause = Cause.hasFails(options.cause) || Cause.hasDies(options.cause) ? `\n${Cause.pretty(options.cause)}` : ""
  return `${options.date.toISOString()}  ${options.logLevel.toUpperCase()} ${module}: ${text}${cause}`
})

export const LoggingLive = Logger.layer([Logger.withConsoleError(lineLogger)])
export const InfoAndAbove = Layer.succeed(References.MinimumLogLevel, "Info")
