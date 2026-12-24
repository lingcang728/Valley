package local.valley.voice

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.content.res.ColorStateList
import android.os.Bundle
import android.provider.Settings
import android.text.InputType
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.concurrent.thread

/** 唯一的一页：没准备好时告诉你还差什么，准备好了就是试一句、几个开关、最近说过的话。 */
class MainActivity : Activity(), SharedPreferences.OnSharedPreferenceChangeListener {
    private lateinit var store: Store
    private lateinit var setup: LinearLayout
    private lateinit var status: TextView
    private lateinit var recent: LinearLayout
    private lateinit var keyState: TextView
    private lateinit var download: ModelDownload
    private var model = ModelDownload.Now(ModelDownload.State.READY)

    private val watch = object : Runnable {
        override fun run() {
            val now = download.now()
            if (now != model) {
                model = now
                refreshSetup()
            }
            if (now.state != ModelDownload.State.READY) status.postDelayed(this, 1000)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        store = Store(this)
        download = ModelDownload(this)
        val page = column().apply { setPadding(px(20), px(12), px(20), px(40)) }
        page.addView(header())
        setup = column()
        page.addView(setup)
        page.addView(tryBox(), wide(top = 20))
        page.addView(options(), wide(top = 14))
        recent = column()
        page.addView(recent, wide(top = 28))
        setContentView(ScrollView(this).apply {
            isFillViewport = true
            clipToPadding = false
            addView(page)
            setOnApplyWindowInsetsListener { v, insets ->
                val b = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.ime() or WindowInsets.Type.displayCutout())
                v.setPadding(b.left, b.top, b.right, b.bottom)
                insets
            }
        })
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 1)
        }
    }

    override fun onResume() {
        super.onResume()
        store.onChange(this, true)
        model = download.now()
        refresh()
        status.post(watch)
        SyncManager.triggerNow(this)
    }

    override fun onPause() {
        store.onChange(this, false)
        status.removeCallbacks(watch)
        super.onPause()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        if (hasFocus) refresh()
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<String>, results: IntArray) = refresh()

    override fun onSharedPreferenceChanged(prefs: SharedPreferences?, key: String?) = refresh()

    // ------------------------------------------------------------------ 各块

    private fun header() = row().apply {
        setPadding(0, px(8), 0, 0)
        addView(ImageView(this@MainActivity).apply { setImageResource(R.drawable.mark) }, LinearLayout.LayoutParams(px(40), px(22)))
        addView(label("山谷", 26f, R.color.ink, bold = true).apply { setPadding(px(12), 0, 0, 0) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        status = label("", 15f, R.color.muted)
        addView(status)
    }

    private fun refresh() {
        refreshSetup()
        keyState.text = if (store.apiKey.isEmpty()) "未填" else "已填"
        showRecent()
    }

    private fun refreshSetup() {
        val steps = buildList<View> {
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                add(item("允许使用麦克风", pill("允许") { requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 1) }))
            }
            if (!enabled()) add(item("打开悬浮球", pill("去打开") { startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }))
            if (model.state != ModelDownload.State.READY) add(modelItem())
        }
        status.text = if (steps.isEmpty()) "可以用了" else "还差 ${steps.size} 步"
        status.setTextColor(getColor(if (steps.isEmpty()) R.color.accent else R.color.danger))
        setup.removeAllViews()
        if (steps.isNotEmpty()) {
            val box = card()
            steps.forEachIndexed { i, step ->
                if (i > 0) box.addView(line())
                box.addView(step)
            }
            setup.addView(box, wide(top = 20))
        }
    }

    private fun modelItem() = when (model.state) {
        ModelDownload.State.RUNNING -> item("正在下载识别模型", label("${model.percent}%", 15f, R.color.muted))
        ModelDownload.State.CHECKING -> item("正在核对识别模型", label("快好了", 15f, R.color.muted))
        ModelDownload.State.WAITING_NETWORK -> item("识别模型下到 ${model.percent}%", label("等网络", 15f, R.color.muted))
        ModelDownload.State.WAITING_WIFI -> item("识别模型 1.6 GB，等 Wi-Fi", pill("用流量下") { restart(metered = true) })
        else -> item("识别模型${model.why}", pill("重新下载") { restart(metered = false) })
    }

    private fun restart(metered: Boolean) {
        model = download.start(metered)
        refreshSetup()
        status.removeCallbacks(watch)
        status.postDelayed(watch, 1000)
    }

    private fun tryBox() = card().apply {
        val box = EditText(this@MainActivity).apply {
            hint = "点这里打开键盘，再点悬浮球说话，说完再点一下"
            background = null
            textSize = 18f
            gravity = Gravity.TOP
            minLines = 4
            maxLines = 9
            setTextColor(getColor(R.color.ink))
            setLineSpacing(0f, 1.2f)
            setPadding(px(18), px(16), px(18), px(16))
        }
        addView(box, wide())
    }

    private fun options() = card().apply {
        addView(item("说完后", Segment(this@MainActivity, listOf("整理", "原话"), if (store.deep) 0 else 1) { store.deep = it == 0 }))
        addView(line())
        keyState = label("", 15f, R.color.muted).apply { setPadding(0, 0, px(4), 0) }
        addView(item("DeepSeek Key", keyState).apply {
            background = ripple()
            setOnClickListener { askKey() }
        })
        addView(line())
        addView(item("整理时参考屏幕文字", Toggle(this@MainActivity, store.readScreen, "整理时参考屏幕文字") { store.readScreen = it }))
        addView(line())
        addView(item("打字时才出现悬浮球", Toggle(this@MainActivity, store.onlyWhileTyping, "打字时才出现悬浮球") { store.onlyWhileTyping = it }))
    }

    private fun askKey() {
        val box = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            hint = if (store.apiKey.isEmpty()) "sk-…" else "已保存，填新的会替换"
        }
        val pad = FrameLayout(this).apply {
            setPadding(px(22), px(8), px(22), 0)
            addView(box)
        }
        AlertDialog.Builder(this).setTitle("DeepSeek Key").setView(pad)
            .setPositiveButton("保存") { _, _ -> if (box.text.isNotBlank()) store.apiKey = box.text.toString() }
            .setNegativeButton("取消", null)
            .apply { if (store.apiKey.isNotEmpty()) setNeutralButton("删掉") { _, _ -> store.apiKey = "" } }
            .show()
    }

    private fun showRecent() {
        thread(name = "valley-recent") {
            Core.ensureStoreSync(this)
            val json = runCatching { JSONObject(Core.listHistory("all", "", 0, 20)) }.getOrNull()
            val arr = json?.optJSONArray("items")
            val items = buildList {
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val o = arr.getJSONObject(i)
                        add(Triple(o.optString("id"), o.optString("body"), o.optLong("started")))
                    }
                }
            }
            runOnUiThread {
                recent.removeAllViews()
                if (items.isEmpty()) return@runOnUiThread
                recent.addView(row().apply {
                    addView(label("最近", 18f, R.color.ink, bold = true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                })
                val today = SimpleDateFormat("yyyyMMdd", Locale.CHINA)
                items.forEach { (id, text, at) ->
                    val pattern = if (today.format(Date(at)) == today.format(Date())) "HH:mm" else "M月d日 HH:mm"
                    val time = SimpleDateFormat(pattern, Locale.CHINA).format(Date(at))
                    recent.addView(card().apply {
                        background = ripple(R.color.card)
                        setPadding(px(18), px(14), px(18), px(14))
                        addView(label(text, 16f, R.color.ink).apply {
                            maxLines = 4
                            ellipsize = TextUtils.TruncateAt.END
                            setLineSpacing(0f, 1.2f)
                        })
                        val stamp = label(time, 13f, R.color.muted).apply { setPadding(0, px(6), 0, 0) }
                        addView(stamp)
                        setOnClickListener {
                            getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("山谷", text))
                            stamp.text = "已复制"
                            stamp.postDelayed({ stamp.text = time }, 1200)
                        }
                        setOnLongClickListener {
                            AlertDialog.Builder(this@MainActivity)
                                .setMessage("会从所有设备删除这条记录？")
                                .setPositiveButton("删除") { _, _ ->
                                    thread(name = "valley-del") {
                                        Core.deleteHistory(id)
                                        store.bumpHistory()
                                        SyncManager.triggerAfter(this@MainActivity, 2000L)
                                    }
                                }
                                .setNegativeButton("取消", null)
                                .show()
                            true
                        }
                    }, wide(top = 8))
                }
            }
        }
    }

    // ------------------------------------------------------------------ 小零件

    private fun enabled() = Settings.Secure.getString(contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES).orEmpty()
        .split(':').any { it.startsWith("$packageName/") }

    private fun column() = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }

    private fun row() = LinearLayout(this).apply { gravity = Gravity.CENTER_VERTICAL }

    private fun card() = column().apply {
        background = shape(R.color.card)
        clipToOutline = true
    }

    private fun shape(color: Int) = GradientDrawable().apply {
        cornerRadius = px(20).toFloat()
        setColor(getColor(color))
        setStroke(px(1), getColor(R.color.line))
    }

    private fun ripple(ground: Int? = null) =
        RippleDrawable(ColorStateList.valueOf(getColor(R.color.line)), ground?.let(::shape), GradientDrawable().apply { setColor(-1); if (ground != null) cornerRadius = px(20).toFloat() })

    private fun line() = View(this).apply {
        setBackgroundColor(getColor(R.color.line))
        layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, px(1)).apply { marginStart = px(18) }
    }

    private fun item(title: String, end: View) = row().apply {
        minimumHeight = px(60)
        setPadding(px(18), px(8), px(14), px(8))
        addView(label(title, 16f, R.color.ink), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        addView(end)
    }

    private fun pill(text: String, run: () -> Unit) = label(text, 15f, R.color.accent_ink, bold = true).apply {
        gravity = Gravity.CENTER
        minHeight = px(40)
        setPadding(px(18), 0, px(18), 0)
        background = GradientDrawable().apply {
            cornerRadius = px(20).toFloat()
            setColor(getColor(R.color.accent))
        }
        setOnClickListener { run() }
    }

    private fun label(s: String, sp: Float, color: Int, bold: Boolean = false) = TextView(this).apply {
        text = s
        textSize = sp
        setTextColor(getColor(color))
        if (bold) typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }

    private fun wide(top: Int = 0) = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = px(top) }
}
