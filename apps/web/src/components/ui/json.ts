import { Option, Schema } from "effect"

const Json = Schema.fromJsonString(Schema.Unknown)
const decode = Schema.decodeUnknownOption(Json)
const encode = Schema.encodeUnknownOption(Json)

export const parseJson = (text: string | null | undefined): unknown => (text == null ? undefined : Option.getOrUndefined(decode(text)))
export const toJson = (value: unknown): string => Option.getOrElse(encode(value), () => "null")
