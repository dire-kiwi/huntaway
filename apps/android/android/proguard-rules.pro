# Rust calls Bridge.command and binds its natives by their names; a page calls postMessage.
-keep class nz.huntaway.rune.Bridge { *; }
-keepclassmembers class * { @android.webkit.JavascriptInterface <methods>; }
