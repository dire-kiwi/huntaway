import { useAtomValue } from "@effect/atom-react"
import { pluginHost } from "@huntaway/client"
import { router, Stack, useLocalSearchParams } from "expo-router"
import { useState } from "react"
import { ActivityIndicator, View } from "react-native"
import { PluginFrame } from "../components/pluginFrame"
import { IconButton, s } from "../components/ui"
import { pageHref, pagePath, type PageRef } from "../logic/pages"
import { connectionAtom, openInBrowser, param, useBoard } from "../state/board"
import { colors } from "../theme"

const redirect = (to: PageRef): void => router.replace({ pathname: "/page", params: { plugin: to.plugin, path: to.path, search: to.search } })

export default function PageScreen() {
  const params = useLocalSearchParams()
  const page: PageRef = { plugin: param(params["plugin"]), path: param(params["path"]), search: param(params["search"]) }
  const host = useBoard((b) => pluginHost(b, pagePath(page.path)))
  const connection = useAtomValue(connectionAtom)
  const [title, setTitle] = useState<string | null>(null)
  const web = connection._tag === "board" ? `${connection.link.url}${pageHref(page)}` : null
  return (
    <View style={s.screen}>
      <Stack.Screen
        options={{
          title: title ?? "",
          headerRight: () => (web ? <IconButton icon="open-outline" label="Open on the web" color={colors.muted} onPress={() => openInBrowser(web)} /> : null),
        }}
      />
      {host === null ? (
        <ActivityIndicator style={{ marginTop: 32 }} color={colors.accent} />
      ) : (
        <PluginFrame key={`${host}/${page.plugin}/${page.path}?${page.search}`} host={host} page={page} fill onTitle={setTitle} onRedirect={redirect} />
      )}
    </View>
  )
}
