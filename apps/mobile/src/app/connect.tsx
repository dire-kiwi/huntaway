import { useAtomRefresh, useAtomValue } from "@effect/atom-react"
import { AsyncResult } from "effect/reactivity"
import { router } from "expo-router"
import { useState } from "react"
import { ActivityIndicator, Pressable, ScrollView, Text, View } from "react-native"
import { Button, ErrorText, Input, KeyboardView, s, Section } from "../components/ui"
import { BOARD_PORT, type BoardLink, type FoundBoard, insecure, parseBoardLink, parsePort, pinOf } from "../logic/connect"
import { boardsOnNetworkAtom, connect, connectionAtom } from "../state/board"
import { colors } from "../theme"

function useConnect() {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const run = (link: BoardLink, pin: string | null = null) => {
    setBusy(true)
    setError(null)
    connect(
      link,
      (why) => {
        setBusy(false)
        if (why !== null) return setError(why)
        if (router.canGoBack()) router.back()
        else router.replace("/")
      },
      pin,
    )
  }
  return { busy, error, setError, run }
}

function FoundRow(p: { readonly board: FoundBoard; readonly open: boolean; readonly onOpen: () => void }) {
  const [pin, setPin] = useState("")
  const { busy, error, run } = useConnect()
  const digits = pinOf(pin)
  const pair = () => {
    if (digits !== null) run({ url: p.board.url, token: "" }, digits)
  }
  return (
    <View style={[s.card, p.open && { borderColor: colors.accent }]}>
      <Pressable accessibilityRole="button" accessibilityLabel={`Board ${p.board.name}`} onPress={p.onOpen} style={{ gap: 2 }}>
        <Text style={s.title}>{p.board.name}</Text>
        <Text style={s.faint}>{p.board.url.replace(/^http:\/\//, "")}</Text>
      </Pressable>
      {p.open &&
        (p.board.pairs ? (
          <View style={{ gap: 8, paddingTop: 6 }}>
            <Text style={s.muted}>On the board, open Settings → Network access, choose Pair a phone, and type the PIN it shows.</Text>
            <Input
              style={{ fontSize: 22, letterSpacing: 6, textAlign: "center" }}
              value={pin}
              onChangeText={setPin}
              onSubmitEditing={pair}
              placeholder="000 000"
              keyboardType="number-pad"
              maxLength={7}
              autoFocus
              accessibilityLabel="PIN"
            />
            {error && <ErrorText>{error}</ErrorText>}
            <Button title="Pair" kind="primary" busy={busy} disabled={digits === null} onPress={pair} />
          </View>
        ) : (
          <Text style={[s.muted, { color: colors.amber }]}>
            This board is older and doesn&apos;t pair by PIN: copy its link from Settings → Network access on the board and paste it below.
          </Text>
        ))}
    </View>
  )
}

function OnThisNetwork() {
  const [portText, setPortText] = useState(String(BOARD_PORT))
  const atom = boardsOnNetworkAtom(parsePort(portText) ?? BOARD_PORT)
  const result = useAtomValue(atom)
  const again = useAtomRefresh(atom)
  const [open, setOpen] = useState<string | null>(null)
  const found = AsyncResult.getOrElse(result, (): ReadonlyArray<FoundBoard> => [])
  const looking = result.waiting || AsyncResult.isInitial(result)
  return (
    <>
      <Section
        title="Boards on this network"
        right={looking ? <ActivityIndicator size="small" color={colors.faint} /> : <Button title="Look again" kind="ghost" small onPress={again} />}
      />
      {found.map((board) => (
        <FoundRow key={board.hostId} board={board} open={open === board.hostId} onOpen={() => setOpen(open === board.hostId ? null : board.hostId)} />
      ))}
      <View style={{ paddingHorizontal: 16, gap: 8 }}>
        {found.length === 0 && (
          <Text style={s.muted}>
            {looking
              ? "Looking on this phone's Wi-Fi…"
              : "No board answered. The phone has to be on the same Wi-Fi as the board, and the board listening on the network (its default)."}
          </Text>
        )}
        <View style={[s.row, { justifyContent: "flex-end" }]}>
          <Text style={s.faint}>Port</Text>
          <Input
            style={{ minHeight: 32, width: 76, paddingHorizontal: 8, fontSize: 13 }}
            value={portText}
            onChangeText={setPortText}
            keyboardType="number-pad"
            maxLength={5}
            accessibilityLabel="Port"
          />
        </View>
      </View>
    </>
  )
}

const Field = ({ label, ...props }: { label: string } & Parameters<typeof Input>[0]) => (
  <View style={{ gap: 6 }}>
    <Text style={s.label}>{label}</Text>
    <Input autoCapitalize="none" autoCorrect={false} accessibilityLabel={label} {...props} />
  </View>
)

function ByAddress() {
  const connection = useAtomValue(connectionAtom)
  const [link, setLink] = useState(connection._tag === "board" ? connection.link.url : "")
  const [secret, setSecret] = useState("")
  const { busy, error, setError, run } = useConnect()
  const parsed = parseBoardLink(link)
  const pin = pinOf(secret)
  const go = () => {
    if ("error" in parsed) return setError(parsed.error)
    run({ url: parsed.url, token: parsed.token === "" && pin === null ? secret.trim() : parsed.token }, parsed.token === "" ? pin : null)
  }
  return (
    <>
      <Section title="Or type its address" />
      <View style={{ paddingHorizontal: 16, gap: 14 }}>
        <Text style={s.muted}>
          For a board on Tailscale, another network or another port: its address, then the PIN it shows in Settings → Network access. Its link from there
          (Reveal, then Copy), token and all, works too.
        </Text>
        <Field label="Board link or address" value={link} onChangeText={setLink} placeholder="http://my-computer:7879" keyboardType="url" />
        {!("error" in parsed) && parsed.token === "" && (
          <Field
            label="PIN or token"
            value={secret}
            onChangeText={setSecret}
            placeholder="The PIN the board shows, or empty if it hands out its token"
            secureTextEntry={secret !== "" && pin === null}
          />
        )}
        {!("error" in parsed) && insecure(parsed.url) && (
          <Text style={[s.faint, { color: colors.amber }]}>
            This address is plain HTTP: what the phone sends the board travels unencrypted. Use it only on a network you trust, such as your own Wi-Fi or
            Tailscale.
          </Text>
        )}
        {error && <ErrorText>{error}</ErrorText>}
        <Button
          title={!("error" in parsed) && parsed.token === "" && pin !== null ? "Pair" : "Connect"}
          kind="primary"
          busy={busy}
          disabled={link.trim() === ""}
          onPress={go}
        />
      </View>
    </>
  )
}

export default function ConnectScreen() {
  return (
    <KeyboardView>
      <ScrollView contentContainerStyle={{ paddingBottom: 32, gap: 4 }} keyboardShouldPersistTaps="handled">
        <OnThisNetwork />
        <ByAddress />
      </ScrollView>
    </KeyboardView>
  )
}
