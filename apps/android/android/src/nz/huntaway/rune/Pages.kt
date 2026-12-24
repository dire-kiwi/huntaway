package nz.huntaway.rune

import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.ApplicationInfo
import android.graphics.Color
import android.view.View
import android.view.WindowInsets
import android.view.inputmethod.InputMethodManager
import android.webkit.CookieManager
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import kotlin.math.roundToInt

/**
 * Plugins' pages: untrusted HTML, each in a web view of its own that can reach nothing of the app's or the phone's, and
 * says what it wants through `ReactNativeWebView.postMessage` (the name the page's bridge knows from apps/mobile). The
 * page's own policy (`FRAME_CSP`) is what keeps it off the network.
 */
class Pages(private val over: FrameLayout, private val focusApp: () -> Unit) {
    private val views = HashMap<Long, WebView>()

    fun load(id: Long, html: String) {
        val view = views.getOrPut(id) { make(id) }
        view.loadDataWithBaseURL("about:blank", html, "text/html", "utf-8", null)
    }

    fun title(id: Long, title: String) {
        views[id]?.contentDescription = title
    }

    /** Puts [id] over `x y w h` (in dp) and hides the others. */
    fun show(id: Long?, place: String) {
        for ((other, view) in views) {
            if (other != id && view.visibility == View.VISIBLE) hide(view)
        }
        val view = views[id] ?: return
        val density = over.resources.displayMetrics.density
        val (x, y, w, h) = place.split(' ').map { (it.toFloat() * density).roundToInt() }
        view.layoutParams = FrameLayout.LayoutParams(w, h).apply {
            leftMargin = x
            topMargin = y
        }
        view.visibility = View.VISIBLE
    }

    private fun hide(view: WebView) {
        if (view.hasFocus()) {
            val keyboard = view.context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
            keyboard.hideSoftInputFromWindow(view.windowToken, 0)
            focusApp()
        }
        view.visibility = View.INVISIBLE
    }

    fun run(id: Long, script: String) {
        views[id]?.evaluateJavascript(script, null)
    }

    fun close(id: Long) {
        val view = views.remove(id) ?: return
        hide(view)
        over.removeView(view)
        view.destroy()
    }

    fun closeAll() {
        views.keys.toList().forEach(::close)
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun make(id: Long): WebView {
        val context = over.context
        val debuggable = context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
        WebView.setWebContentsDebuggingEnabled(debuggable)
        CookieManager.getInstance().setAcceptCookie(false)
        return WebView(context).apply {
            settings.apply {
                javaScriptEnabled = true
                javaScriptCanOpenWindowsAutomatically = false
                setSupportMultipleWindows(false)
                allowFileAccess = false
                allowContentAccess = false
                domStorageEnabled = false
                cacheMode = WebSettings.LOAD_NO_CACHE
                setGeolocationEnabled(false)
                mediaPlaybackRequiresUserGesture = true
            }
            CookieManager.getInstance().setAcceptThirdPartyCookies(this, false)
            addJavascriptInterface(Post(id), "ReactNativeWebView")
            webViewClient = Client(id)
            webChromeClient = Chrome
            setBackgroundColor(BACKGROUND)
            // Rust has already made room for the bars and the keyboard, and the page would do it a second time.
            setOnApplyWindowInsetsListener { _, insets -> none(insets) }
            visibility = View.INVISIBLE
            over.addView(this, FrameLayout.LayoutParams(0, 0))
        }
    }

    @Suppress("DEPRECATION")
    private fun none(insets: WindowInsets): WindowInsets = insets.consumeSystemWindowInsets()

    private class Post(private val id: Long) {
        @JavascriptInterface
        fun postMessage(text: String) = Bridge.event("web.message", id, text)
    }

    /** A page stays where it is: what it links to, it asks for. */
    private inner class Client(private val id: Long) : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean =
            !HERE.containsMatchIn(request.url.toString())

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            close(id)
            Bridge.event("web.gone", id, "")
            return true
        }
    }

    private object Chrome : WebChromeClient() {
        override fun onPermissionRequest(request: PermissionRequest) = request.deny()
    }

    private companion object {
        val HERE = Regex("^about:(blank|srcdoc)", RegexOption.IGNORE_CASE)
        val BACKGROUND = Color.rgb(0x0b, 0x0b, 0x0e)
    }
}
