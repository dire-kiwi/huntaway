import type { Nodes, Parents, Root } from "mdast"
import { fromMarkdown } from "mdast-util-from-markdown"
import { gfmFromMarkdown } from "mdast-util-gfm"
import { gfm } from "micromark-extension-gfm"
import { createContext, memo, type ReactNode, useContext } from "react"
import { Platform, ScrollView, StyleSheet, Text, View } from "react-native"
import { openMessageLink } from "../state/board"
import { colors } from "../theme"

const Leave = createContext<(() => void) | undefined>(undefined)
const mono = Platform.select({ ios: "Menlo", default: "monospace" })

function Link({ url, children }: { readonly url: string; readonly children: ReactNode }) {
  const leave = useContext(Leave)
  return (
    <Text
      style={st.link}
      onPress={() => {
        if (openMessageLink(url)) leave?.()
      }}
    >
      {children}
    </Text>
  )
}

export function parseMarkdown(text: string): Root {
  try {
    return fromMarkdown(text, { extensions: [gfm()], mdastExtensions: [gfmFromMarkdown()] })
  } catch {
    return { type: "root", children: [{ type: "paragraph", children: [{ type: "text", value: text }] }] }
  }
}

const inline = (nodes: ReadonlyArray<Nodes>, key: string): Array<ReactNode> => nodes.map((n, i) => inlineNode(n, `${key}${i}`))

const INLINE_STYLE = { strong: "strong", emphasis: "em", delete: "del" } as const

function inlineNode(n: Nodes, k: string): ReactNode {
  if (n.type === "text" || n.type === "html") return n.value
  if (n.type === "break") return "\n"
  if (n.type === "image") return `[${n.alt ?? "image"}]`
  if (n.type === "inlineCode")
    return (
      <Text key={k} style={st.code}>
        {n.value}
      </Text>
    )
  if (n.type === "link")
    return (
      <Link key={k} url={n.url}>
        {inline(n.children, k)}
      </Link>
    )
  const kids = "children" in n ? inline(n.children, k) : []
  const key = n.type === "strong" || n.type === "emphasis" || n.type === "delete" ? INLINE_STYLE[n.type] : undefined
  return key ? (
    <Text key={k} style={st[key]}>
      {kids}
    </Text>
  ) : (
    kids
  )
}

const bulletOf = (checked: boolean | null | undefined, n: number | null): string =>
  checked === true ? "☑" : checked === false ? "☐" : n === null ? "•" : `${n}.`

const blocks = (parent: Parents, key: string): Array<ReactNode> => parent.children.map((c, i) => block(c, `${key}.${i}`))

function block(n: Nodes, key: string): ReactNode {
  if (n.type === "paragraph" || n.type === "html")
    return (
      <Text key={key} style={st.p}>
        {n.type === "html" ? n.value : inline(n.children, key)}
      </Text>
    )
  if (n.type === "heading")
    return (
      <Text key={key} style={[st.p, st.h, n.depth <= 2 && st.h1]}>
        {inline(n.children, key)}
      </Text>
    )
  if (n.type === "code")
    return (
      <ScrollView key={key} horizontal style={st.pre} contentContainerStyle={st.preInner}>
        <Text style={st.preText}>{n.value}</Text>
      </ScrollView>
    )
  if (n.type === "blockquote")
    return (
      <View key={key} style={st.quote}>
        {blocks(n, key)}
      </View>
    )
  if (n.type === "list")
    return (
      <View key={key} style={st.list}>
        {n.children.map((item, i) => (
          <View key={`${key}.${i}`} style={st.item}>
            <Text style={st.bullet}>{bulletOf(item.checked, n.ordered === true ? (n.start ?? 1) + i : null)}</Text>
            <View style={st.itemBody}>{blocks(item, `${key}.${i}`)}</View>
          </View>
        ))}
      </View>
    )
  if (n.type === "thematicBreak") return <View key={key} style={st.hr} />
  if (n.type === "table")
    return (
      <ScrollView key={key} horizontal style={st.table}>
        <View>
          {n.children.map((row, r) => (
            <View key={r} style={[st.row, r === 0 && st.headRow]}>
              {row.children.map((cell, c) => (
                <Text key={c} style={[st.cell, r === 0 && st.strong]}>
                  {inline(cell.children, `${key}.${r}.${c}`)}
                </Text>
              ))}
            </View>
          ))}
        </View>
      </ScrollView>
    )
  return "children" in n ? <View key={key}>{blocks(n, key)}</View> : null
}

export const Markdown = memo(function Markdown({ text, onLeave }: { readonly text: string; readonly onLeave?: () => void }) {
  return (
    <Leave.Provider value={onLeave}>
      <View style={st.root}>{blocks(parseMarkdown(text), "md")}</View>
    </Leave.Provider>
  )
})

const st = StyleSheet.create({
  root: { gap: 8 },
  p: { color: colors.fg, fontSize: 16, lineHeight: 23 },
  h: { fontWeight: "700", marginTop: 4 },
  h1: { fontSize: 18 },
  strong: { fontWeight: "700" },
  em: { fontStyle: "italic" },
  del: { textDecorationLine: "line-through" },
  code: { fontFamily: mono, fontSize: 14, backgroundColor: colors.raised, color: "#e5c07b" },
  link: { color: colors.accent, textDecorationLine: "underline" },
  pre: { backgroundColor: colors.raised, borderRadius: 6, borderWidth: StyleSheet.hairlineWidth, borderColor: colors.line },
  preInner: { padding: 10 },
  preText: { fontFamily: mono, fontSize: 13, lineHeight: 19, color: colors.fg },
  quote: { borderLeftWidth: 3, borderLeftColor: colors.line, paddingLeft: 10, gap: 6 },
  list: { gap: 4 },
  item: { flexDirection: "row", gap: 6 },
  bullet: { color: colors.muted, fontSize: 16, lineHeight: 23, minWidth: 14 },
  itemBody: { flex: 1, gap: 4 },
  hr: { height: StyleSheet.hairlineWidth, backgroundColor: colors.line, marginVertical: 6 },
  table: { borderWidth: StyleSheet.hairlineWidth, borderColor: colors.line, borderRadius: 4 },
  row: { flexDirection: "row" },
  headRow: { backgroundColor: colors.raised },
  cell: { color: colors.fg, fontSize: 13, padding: 6, minWidth: 80, maxWidth: 220, borderRightWidth: StyleSheet.hairlineWidth, borderColor: colors.line },
})
