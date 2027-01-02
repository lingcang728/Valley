package local.valley.voice

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.window.OnBackInvokedDispatcher
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.io.InputStream

/**
 * 录音纪要页。界面就是电脑端那一页（`app/src/phone.tsx` 打进 assets），图文块两边画得一样；
 * 录音、存取走这里。网页只能访问 [HOST] 这个假域名，请求全部在本机截下来，不联网。
 */
class MinutesActivity : Activity() {
    private lateinit var web: WebView
    private val main = Handler(Looper.getMainLooper())
    private val poll = object : Runnable {
        override fun run() {
            Minutes.soon(this@MinutesActivity)
            main.postDelayed(this, 15_000)
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(saved: Bundle?) {
        UiKit.applyThemeMode(this, Store(this).themeMode)
        super.onCreate(saved)
        window.setDecorFitsSystemWindows(false)
        val night = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
        val bars = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        web = WebView(this).apply {
            setBackgroundColor(getColor(R.color.canvas))
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.textZoom = 100
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            settings.mediaPlaybackRequiresUserGesture = false
            overScrollMode = WebView.OVER_SCROLL_NEVER
            webViewClient = Local()
            loadUrl("https://$HOST/phone.html?theme=${if (night) "dark" else "light"}")
        }
        val box = FrameLayout(this).apply {
            setBackgroundColor(getColor(R.color.canvas))
            addView(web, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
            setOnApplyWindowInsetsListener { v, i ->
                val s = i.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
                v.setPadding(s.left, s.top, s.right, s.bottom)
                i
            }
        }
        setContentView(box)
        // 要在 setContentView 之后：之前还没有 DecorView，取 insetsController 会直接崩。
        window.insetsController?.setSystemBarsAppearance(if (night) 0 else bars, bars)
        onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT) {
            web.evaluateJavascript("!!(window.valleyBack&&window.valleyBack())") { if (it != "true") finish() }
        }
    }

    override fun onResume() {
        super.onResume()
        Minutes.onChange = { main.post { web.evaluateJavascript("dispatchEvent(new Event('minutes'))", null) } }
        Minutes.onChange?.invoke()
        main.post(poll)
    }

    override fun onPause() {
        Minutes.onChange = null
        main.removeCallbacks(poll)
        super.onPause()
    }

    override fun onDestroy() {
        web.destroy()
        super.onDestroy()
    }

    override fun onRequestPermissionsResult(code: Int, names: Array<String>, results: IntArray) {
        if (code == MIC && results.firstOrNull() == PackageManager.PERMISSION_GRANTED) RecordService.start(this)
    }

    private inner class Local : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, r: WebResourceRequest) = true

        override fun shouldInterceptRequest(view: WebView, r: WebResourceRequest): WebResourceResponse {
            val path = r.url.path.orEmpty().trimStart('/')
            if (r.url.host != HOST) return reply(404, "text/plain", "".byteInputStream())
            if (path.startsWith("api/")) {
                // 图文块的代码跑在隔离的小框里，它发不出带这个头的请求，碰不到录音。
                if (r.requestHeaders.none { it.key.equals("X-Valley", true) }) return reply(403, "text/plain", "".byteInputStream())
                val arg = runCatching { JSONObject(r.url.getQueryParameter("a") ?: "{}") }.getOrDefault(JSONObject())
                return runCatching { api(path.removePrefix("api/"), arg) }.getOrElse { json(JSONObject().put("error", it.message ?: "出错了")) }
            }
            val type = when (path.substringAfterLast('.')) {
                "html" -> "text/html"
                "js" -> "text/javascript"
                "css" -> "text/css"
                "svg" -> "image/svg+xml"
                "woff2" -> "font/woff2"
                else -> "application/octet-stream"
            }
            return runCatching { reply(200, type, assets.open("minutes/$path")) }.getOrElse { reply(404, "text/plain", "".byteInputStream()) }
        }
    }

    private fun api(name: String, a: JSONObject): WebResourceResponse {
        val id = a.optString("id")
        val out: Any? = when (name) {
            "minutes_list" -> Minutes.list(this)
            "minutes_get" -> Minutes.get(this, id) ?: throw IllegalStateException("没有这份纪要")
            "minutes_audio" -> return reply(200, "audio/aac", (Minutes.audio(this, id) ?: throw IllegalStateException("录音文件不在了")).inputStream())
            "minutes_record" -> {
                main.post {
                    if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) RecordService.start(this)
                    else requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), MIC)
                }
                null
            }
            "minutes_failed" -> RecordService.failed.also { RecordService.failed = "" }
            "minutes_level" -> RecordService.now?.takeIf { it.id == id }?.let { JSONArray(listOf(it.level().toDouble(), it.ms())) }
            "minutes_pause" -> {
                RecordService.now?.pause(a.optBoolean("on"))
                Minutes.onChange?.invoke()
                null
            }
            "minutes_stop" -> {
                main.post { RecordService.stop(this) }
                null
            }
            "minutes_delete" -> {
                Minutes.delete(this, id)
                null
            }
            "copy" -> {
                main.post { getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("纪要", a.optString("text"))) }
                null
            }
            "close" -> {
                main.post(::finish)
                null
            }
            else -> throw IllegalStateException("没有这个操作")
        }
        return json(JSONObject().put("ok", out ?: JSONObject.NULL))
    }

    private fun json(o: JSONObject) = reply(200, "application/json", ByteArrayInputStream(o.toString().toByteArray()))

    private fun reply(code: Int, type: String, body: InputStream) =
        WebResourceResponse(type, "utf-8", code, if (code == 200) "OK" else "No", mapOf("Cache-Control" to "no-store"), body)

    private companion object {
        const val HOST = "valley.invalid"
        const val MIC = 7
    }
}
