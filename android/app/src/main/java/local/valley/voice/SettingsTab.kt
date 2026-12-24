package local.valley.voice

import android.app.Activity
import android.app.AlertDialog
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.ExecutorService

/**
 * 设置页：
 * 整理或原话、DeepSeek Key、读屏开关、改词自动记住、云同步、只在打字时出现悬浮球、外观深浅色、识别模型状态、试说一句。
 */
class SettingsTab(
    private val activity: Activity,
    private val store: Store,
    private val io: ExecutorService,
    private val onRestartModel: (Boolean) -> Unit,
) {
    private lateinit var setupBox: LinearLayout
    private lateinit var readyTag: TextView
    private lateinit var keyState: TextView
    private lateinit var tokenState: TextView
    private lateinit var syncStatusView: TextView
    private lateinit var syncNowBtn: TextView
    private lateinit var syncToggle: Toggle
    private lateinit var modelBox: LinearLayout

    val root: View = buildView()

    private fun buildView(): View {
        val page = UiKit.column(activity).apply {
            setPadding(activity.px(16), activity.px(12), activity.px(16), activity.px(32))
            isFocusable = true
            isFocusableInTouchMode = true
            descendantFocusability = ViewGroup.FOCUS_BEFORE_DESCENDANTS
        }
        val header = UiKit.row(activity).apply {
            addView(UiKit.label(activity, "设置", UiKit.FS_DISPLAY, R.color.ink, bold = true))
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            readyTag = UiKit.tag(activity, "")
            addView(readyTag)
        }
        page.addView(header)

        setupBox = UiKit.column(activity)
        page.addView(setupBox)

        // 1. 识别与整理
        page.addView(sectionLabel("识别与整理"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            addView(UiKit.item(activity, "说完后", Segment(activity, listOf("整理", "原话"), if (store.deep) 0 else 1) {
                store.deep = it == 0
            }))
            addView(UiKit.line(activity))
            keyState = UiKit.label(activity, "", UiKit.FS_BODY, R.color.muted).apply { setPadding(0, 0, activity.px(4), 0) }
            addView(UiKit.item(activity, "DeepSeek Key", keyState).apply {
                background = UiKit.ripple(activity)
                setOnClickListener { askKey() }
            })
            addView(UiKit.line(activity))
            addView(UiKit.item(activity, "整理时参考屏幕文字", Toggle(activity, store.readScreen, "整理时参考屏幕文字") {
                store.readScreen = it
            }))
            addView(UiKit.line(activity))
            addView(UiKit.item(activity, "改词自动记住", Toggle(activity, store.learnAuto, "改词自动记住") {
                store.learnAuto = it
            }))
        })

        // 2. 云同步
        page.addView(sectionLabel("云同步"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            syncToggle = Toggle(activity, store.syncEnabled, "开启云同步") { on ->
                store.syncEnabled = on
                refreshSyncState()
                if (on && store.syncToken.isNotBlank()) {
                    SyncManager.triggerNow(activity)
                }
            }
            addView(UiKit.item(activity, "开启云同步", syncToggle))
            addView(UiKit.line(activity))
            tokenState = UiKit.label(activity, "", UiKit.FS_BODY, R.color.muted).apply { setPadding(0, 0, activity.px(4), 0) }
            addView(UiKit.item(activity, "同步令牌", tokenState).apply {
                background = UiKit.ripple(activity)
                setOnClickListener { askSyncToken() }
            })
            addView(UiKit.line(activity))
            syncNowBtn = UiKit.pill(activity, "立即同步", primary = true) {
                if (!store.syncEnabled) {
                    syncStatusView.text = "请先开启云同步"
                    syncStatusView.setTextColor(activity.getColor(R.color.danger))
                    return@pill
                }
                syncNowBtn.isEnabled = false
                syncStatusView.text = "正在同步…"
                syncStatusView.setTextColor(activity.getColor(R.color.muted))
                SyncManager.triggerNow(activity) {
                    syncNowBtn.isEnabled = true
                    refreshSyncState()
                }
            }
            val statusRow = UiKit.row(activity).apply {
                minimumHeight = activity.px(56)
                setPadding(activity.px(16), activity.px(10), activity.px(14), activity.px(10))
                syncStatusView = UiKit.label(activity, "未同步", UiKit.FS_HINT, R.color.muted)
                addView(syncStatusView, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(10) })
                addView(syncNowBtn)
            }
            addView(statusRow)
        })

        // 3. 悬浮球与外观
        page.addView(sectionLabel("悬浮球与外观"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            addView(UiKit.item(activity, "打字时才出现悬浮球", Toggle(activity, store.onlyWhileTyping, "打字时才出现悬浮球") {
                store.onlyWhileTyping = it
            }))
            addView(UiKit.line(activity))
            val themeIdx = when (store.themeMode) {
                "light" -> 1
                "dark" -> 2
                else -> 0
            }
            addView(UiKit.item(activity, "外观", Segment(activity, listOf("系统", "浅色", "深色"), themeIdx, compact = true) { idx ->
                val mode = when (idx) {
                    1 -> "light"
                    2 -> "dark"
                    else -> "system"
                }
                store.themeMode = mode
                UiKit.applyThemeMode(activity, mode)
            }))
        })

        // 4. 识别模型
        page.addView(sectionLabel("识别模型"), UiKit.wide(activity, top = 16, bottom = 6))
        modelBox = UiKit.card(activity)
        page.addView(modelBox)

        // 5. 试说一句
        page.addView(sectionLabel("试说一句"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            val box = EditText(activity).apply {
                hint = "点这里打开键盘，再点悬浮球说话，说完再点一下"
                background = null
                textSize = UiKit.FS_BODY
                gravity = Gravity.TOP
                minLines = 3
                maxLines = 8
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.muted))
                setLineSpacing(0f, 1.25f)
                setPadding(activity.px(16), activity.px(14), activity.px(16), activity.px(14))
            }
            addView(box, UiKit.wide(activity))
        })

        return ScrollView(activity).apply {
            isFillViewport = true
            clipToPadding = false
            addView(page)
        }
    }

    private fun sectionLabel(title: String) = UiKit.label(activity, title, UiKit.FS_HINT, R.color.muted, bold = true).apply {
        setPadding(activity.px(4), 0, 0, 0)
    }

    fun refresh(model: ModelDownload.Now) {
        UiKit.populateSetupBanner(activity, setupBox, model, onRestartModel)
        val missing = UiKit.missingStepCount(activity, model)
        readyTag.text = if (missing == 0) "可以用了" else "还差 $missing 步"
        readyTag.setTextColor(activity.getColor(if (missing == 0) R.color.accent_ink_soft else R.color.danger))
        (readyTag.background as? android.graphics.drawable.GradientDrawable)?.setColor(
            activity.getColor(if (missing == 0) R.color.accent_soft else R.color.danger_soft),
        )

        keyState.text = if (store.apiKey.isEmpty()) "未填" else "已填"
        tokenState.text = if (store.syncToken.isEmpty()) "未填" else "已填"
        syncToggle.setChecked(store.syncEnabled)

        modelBox.removeAllViews()
        modelBox.addView(UiKit.modelRow(activity, model, onRestartModel))
        refreshSyncState()
    }

    fun refreshSyncState() {
        io.execute {
            Core.ensureStoreSync(activity)
            val raw = runCatching { Core.syncState() }.getOrDefault("{}")
            val o = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
            val lastAt = o.optLong("last_sync_at", 0L)
            val lastErr = o.optString("last_error")
            val pending = o.optLong("pending", 0L)
            activity.runOnUiThread {
                val (text, isErr) = when {
                    SyncManager.syncing -> "正在同步…" to false
                    !store.syncEnabled -> "云同步已关闭" to false
                    store.syncToken.isBlank() -> "请先填写同步令牌" to true
                    lastErr.isNotEmpty() -> lastErr to true
                    lastAt > 0L -> {
                        val fmt = SimpleDateFormat("M月d日 HH:mm", Locale.CHINA).format(Date(lastAt))
                        val extra = if (pending > 0) " · 待传 $pending 条" else ""
                        "上次同步 $fmt$extra" to false
                    }
                    else -> "尚未同步${if (pending > 0) " · 待传 $pending 条" else ""}" to false
                }
                syncStatusView.text = text
                syncStatusView.setTextColor(activity.getColor(if (isErr) R.color.danger else R.color.muted))
            }
        }
    }

    private fun askKey() {
        val box = EditText(activity).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            hint = if (store.apiKey.isEmpty()) "sk-…" else "已保存，填新的会替换"
        }
        val pad = FrameLayout(activity).apply {
            setPadding(activity.px(22), activity.px(8), activity.px(22), 0)
            addView(box)
        }
        AlertDialog.Builder(activity)
            .setTitle("DeepSeek Key")
            .setView(pad)
            .setPositiveButton("保存") { _, _ ->
                if (box.text.isNotBlank()) store.apiKey = box.text.toString()
                keyState.text = if (store.apiKey.isEmpty()) "未填" else "已填"
            }
            .setNegativeButton("取消", null)
            .apply {
                if (store.apiKey.isNotEmpty()) {
                    setNeutralButton("删掉") { _, _ ->
                        store.apiKey = ""
                        keyState.text = "未填"
                    }
                }
            }
            .show()
    }

    private fun askSyncToken() {
        val box = EditText(activity).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            hint = if (store.syncToken.isEmpty()) "输入云同步私人令牌" else "已加密保存，填新的会替换"
        }
        val pad = FrameLayout(activity).apply {
            setPadding(activity.px(22), activity.px(8), activity.px(22), 0)
            addView(box)
        }
        AlertDialog.Builder(activity)
            .setTitle("同步令牌")
            .setView(pad)
            .setPositiveButton("保存") { _, _ ->
                if (box.text.isNotBlank()) {
                    store.syncToken = box.text.toString()
                    tokenState.text = "已填"
                    if (store.syncEnabled) SyncManager.triggerNow(activity)
                }
            }
            .setNegativeButton("取消", null)
            .apply {
                if (store.syncToken.isNotEmpty()) {
                    setNeutralButton("清空") { _, _ ->
                        store.syncToken = ""
                        tokenState.text = "未填"
                        refreshSyncState()
                    }
                }
            }
            .show()
    }
}
