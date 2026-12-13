import { type Ref, useImperativeHandle, useMemo, useRef } from "react"
import { WebView } from "react-native-webview"
import { deliverScript, type FrameReply, parseJson } from "../logic/pages"
import { colors } from "../theme"

export interface FrameHandle {
  readonly deliver: (reply: FrameReply) => void
}

export interface FrameViewProps {
  readonly html: string
  readonly title: string
  readonly height: number | null
  readonly onMessage: (data: unknown) => void
  readonly ref?: Ref<FrameHandle>
}

export function FrameView({ html, title, height, onMessage, ref }: FrameViewProps) {
  const web = useRef<WebView<object>>(null)
  useImperativeHandle(ref, () => ({ deliver: (reply) => web.current?.injectJavaScript(deliverScript(reply)) }), [])
  const source = useMemo(() => ({ html, baseUrl: "about:blank" }), [html])
  return (
    <WebView<object>
      ref={web}
      accessibilityLabel={title}
      source={source}
      originWhitelist={["*"]}
      onShouldStartLoadWithRequest={(req) => /^about:(blank|srcdoc)/i.test(req.url)}
      onMessage={(e) => onMessage(parseJson(e.nativeEvent.data))}
      setSupportMultipleWindows={false}
      javaScriptCanOpenWindowsAutomatically={false}
      domStorageEnabled={false}
      incognito
      cacheEnabled={false}
      thirdPartyCookiesEnabled={false}
      sharedCookiesEnabled={false}
      allowFileAccess={false}
      allowFileAccessFromFileURLs={false}
      allowUniversalAccessFromFileURLs={false}
      geolocationEnabled={false}
      allowsLinkPreview={false}
      dataDetectorTypes="none"
      allowsBackForwardNavigationGestures={false}
      mediaPlaybackRequiresUserAction
      automaticallyAdjustContentInsets={false}
      contentInsetAdjustmentBehavior="never"
      scrollEnabled={height === null}
      nestedScrollEnabled
      style={height === null ? { flex: 1, backgroundColor: colors.bg } : { height, flexGrow: 0, backgroundColor: "transparent" }}
      containerStyle={height === null ? { flex: 1 } : { height, flexGrow: 0 }}
    />
  )
}
