export interface CatalogModel {
  readonly id: string
  readonly revision: string
  readonly name: string
  readonly description: string
  readonly filename: string
  readonly size: number
  readonly sha256: string
  readonly languages: ReadonlyArray<string>
  readonly recommended: boolean
}

const WHISPER =
  "af am ar as az ba be bg bn bo br bs ca cs cy da de el en es et eu fa fi fo fr gl gu haw ha he hi hr ht hu hy id is it ja jw ka kk km kn ko la lb ln lo lt lv mg mi mk ml mn mr ms mt my ne nl nn no oc pa pl ps pt ro ru sa sd si sk sl sn so sq sr su sv sw ta te tg th tk tl tr tt uk ur uz vi yi yo zh"

const ROWS = [
  "parakeet-unified-en-0.6b|7e948f21b7bdbac698d3318db9d350f1096f3b6c|Parakeet Unified English 0.6B|The best all-round choice|731357568|4b50b6dd862bf6e346929aaf4f5eaacec003bfa3f56462d6c874b41ef2f38795|en|1",
  "nemotron-3.5-asr-streaming-0.6b|6d44e540bc31b0de1dbe174a3cea87f53a7f22fb|Nemotron Streaming 3.5|Fast and accurate in many languages|751094240|b94545b313b3223fda7b2857a52681da813935c2127643d1e9ff0c23d988089c|en es fr it pt nl de tr ru ar hi ja ko vi uk pl sv cs nb da bg fi hr sk zh hu ro et|1",
  "canary-180m-flash|46b86384d1db59108d6e060a0fc00924cb58499f|Canary 180M Flash|Small and fast, on any hardware|218447648|f942ab746040b531a29ab78ca3afc8dc9564efd8e4c942b5541e53644be9c408|en de es fr|0",
  `whisper-small|c0214bd34be9296695486f838e0142f900803159|Whisper Small|The most languages, in a small model; slower than the others|269751136|9b9c8811bbcc82a7766f0fb0925614bdacb0923b2cc630daeac17108b655b860|${WHISPER}|0`,
  "moonshine-base|3ef112378a8cf46ac8b278d9bfa2d15c846704b8|Moonshine Base|The smallest download|77476480|7f0027dfd857d310b63a85ef57cadf183da712cc374f85a648f8bc18aaa2efc8|en|0",
]

export const CATALOG: ReadonlyArray<CatalogModel> = ROWS.map((row) => {
  const [slug = "", revision = "", name = "", description = "", size = "0", sha256 = "", langs = "", rec = "0"] = row.split("|")
  return {
    id: `handy-computer/${slug}-gguf`,
    revision,
    name,
    description,
    filename: `${slug}-Q8_0.gguf`,
    size: Number(size),
    sha256,
    languages: langs.split(" "),
    recommended: rec === "1",
  }
})

export const modelUrl = (m: Pick<CatalogModel, "id" | "revision" | "filename">) => `https://huggingface.co/${m.id}/resolve/${m.revision}/${m.filename}`
