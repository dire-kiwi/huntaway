import { Schema } from "effect"

/** RFC 3339 UTC timestamp string with milliseconds. */
export const Timestamp = Schema.String.pipe(Schema.brand("Timestamp"))
export type Timestamp = typeof Timestamp.Type
