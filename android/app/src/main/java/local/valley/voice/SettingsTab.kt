package local.valley.voice

import android.app.Activity
import android.os.Handler
import android.os.Looper
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.ExecutorService

/**
 * 设置页（原生安卓 M3 重构）：
 * - M3 不透明分组卡片 + 原生弹簧开关与分段轨道；
 * - 在「识别模型与性能」中提供「模型常驻内存」开关、实时进程内存占用（与开发者选项同口径 PSS）、
 *   当前加速后端（如 KleidiAI SME2 + Repack）与最近听写分阶段耗时。
 */
class SettingsTab(
    private val activity: Activity,
    private val store: Store,
    private val io: ExecutorService,
    private val onRestartModel: (Boolean) -> Unit,
    private val onContentScrolled: () -> Unit = {},
) {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var pageView: LinearLayout
    private lateinit var setupBox: LinearLayout
    private lateinit var readyTag: TextView
    private lateinit var keyState: TextView
    private lateinit var tokenState: TextView
    private lateinit var syncStatusView: TextView
    private lateinit var syncNowBtn: TextView
    private lateinit var lanStatus: TextView
    private lateinit var pairButton: TextView
    private lateinit var localSync: TextView
    val scanner = PairScanner(activity, io) { qr ->
        val host = qr.getJSONArray("hosts").getString(0)
        BottomSheet.showConfirm(
            activity, "与这台电脑配对？",
            "确认这是你电脑山谷显示的二维码（$host）。配对后会双向同步历史和词典，不传录音与密钥。",
            "配对并同步", danger = false,
        ) {
            lanStatus.text = "正在连接电脑…"
            SyncManager.pair(activity, qr) { result ->
                if (!activity.isDestroyed) {
                    refreshSyncState()
                    result.onFailure { e ->
                        BottomSheet.showHelp(activity, "直连失败",
                            if (e is IllegalStateException) e.message.orEmpty() else "请确认两端处于同一 Wi-Fi，并重新生成配对码。")
                    }
                }
            }
        }
    }
    private lateinit var syncToggle: Toggle
    private lateinit var syncAutoToggle: Toggle
    private lateinit var modelBox: LinearLayout
    private lateinit var runtimeStateView: TextView
    private lateinit var runtimeActionView: TextView
    private lateinit var memStateView: TextView
    private lateinit var accelStateView: TextView
    private lateinit var timingDetailView: TextView

    private val pollRuntime = Runnable { refreshModelRuntime() }

    val root: View = buildView()

    fun setBottomInset(insetPx: Int) {
        if (::pageView.isInitialized) {
            pageView.setPadding(
                activity.px(16),
                activity.px(10),
                activity.px(16),
                activity.px(UiKit.LIST_BOTTOM_PAD_DP) + insetPx,
            )
        }
    }

    private fun buildView(): View {
        val page = UiKit.column(activity).apply {
            setPadding(activity.px(16), activity.px(10), activity.px(16), activity.px(UiKit.LIST_BOTTOM_PAD_DP))
            isFocusable = true
            isFocusableInTouchMode = true
            descendantFocusability = ViewGroup.FOCUS_BEFORE_DESCENDANTS
        }
        pageView = page
        val header = UiKit.row(activity).apply {
            minimumHeight = activity.px(44)
            addView(UiKit.label(activity, "设置", UiKit.FS_TITLE, R.color.ink, bold = true))
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            readyTag = UiKit.tag(activity, "")
            addView(readyTag)
        }
        page.addView(header)

        setupBox = UiKit.column(activity)
        page.addView(setupBox)

        // 1. 识别与整理
        page.addView(sectionLabel("识别与整理"), UiKit.wide(activity, top = 14, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            addView(UiKit.item(activity, "说完后", Segment(activity, listOf("原话", "整理"), if (store.deep) 1 else 0) {
                store.deep = it == 1
            }))
            addView(UiKit.line(activity))
            keyState = UiKit.label(activity, "", UiKit.FS_BODY, R.color.muted).apply { setPadding(0, 0, activity.px(4), 0) }
            addView(UiKit.item(activity, "DeepSeek 接口与测速", keyState).apply {
                background = UiKit.ripple(activity)
                setOnClickListener { openApiPanel() }
            })
            addView(UiKit.line(activity))
            val (screenRow, _) = switchRow(
                activity,
                "整理时参考屏幕文字",
                store.readScreen,
                help = {
                    BottomSheet.showHelp(
                        activity,
                        "整理时参考屏幕文字",
                        "仅在「整理」模式下于后台读取当前窗口可见文字与光标上下文，用于辅助纠正专名和同音词。\n\n密码框不读；包含密码、密钥、验证码或链接的行会自动过滤；屏幕原文只在内存中临时使用，绝不写盘、不进历史也不上传云同步。",
                    )
                },
            ) { store.readScreen = it }
            addView(screenRow)
            addView(UiKit.line(activity))
            val (learnRow, _) = switchRow(
                activity,
                "改词自动记住",
                store.learnAuto,
                help = {
                    BottomSheet.showHelp(
                        activity,
                        "改词自动记住",
                        "上屏后在 60 秒内观察同一个输入框（拼音组字期间不判断，停下 0.9 秒后提取）。当你把听错的专名改成正确写法时，山谷会自动记入词典并在悬浮球旁弹出 6 秒「撤销」条。\n\n换框、清空、进入密码框或开始新录音都会立刻停止观察。",
                    )
                },
            ) { store.learnAuto = it }
            addView(learnRow)
        })

        // 2. 云同步
        page.addView(sectionLabel("电脑直连"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            lanStatus = UiKit.label(activity, "", UiKit.FS_HINT, R.color.muted).apply {
                setPadding(activity.px(16), activity.px(12), activity.px(16), activity.px(4))
            }
            addView(lanStatus)
            val actions = UiKit.row(activity).apply {
                setPadding(activity.px(14), activity.px(8), activity.px(14), activity.px(12))
            }
            pairButton = UiKit.pill(activity, "扫码配对") {
                if (!store.paired) scanner.show() else {
                    BottomSheet.showConfirm(activity, "解除电脑配对？", "仅移除本机连接凭据。保留两端历史、词典和云端队列。", "解除配对") {
                        store.lanPeer = ""
                        store.lanLast = 0
                        refreshSyncState()
                    }
                }
            }.apply { minHeight = activity.px(44) }
            localSync = UiKit.pill(activity, "立即同步", primary = true) {
                localSync.isEnabled = false
                SyncManager.triggerNow(activity, manual = true) { result ->
                    if (!activity.isDestroyed) {
                        refreshSyncState()
                        if (result.isFailure && store.lanLast == 0L) {
                            BottomSheet.showHelp(activity, "电脑暂时未连接", "请确认已连接同一 Wi-Fi，电脑上的山谷正在运行。电脑网络地址变化后可重新配对。")
                        }
                    }
                }
            }.apply { minHeight = activity.px(44) }
            actions.addView(pairButton, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            actions.addView(localSync, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = activity.px(10) })
            addView(actions)
            refreshLan()
        })

        page.addView(sectionLabel("云同步"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            val (masterRow, mToggle) = switchRow(
                activity,
                "开启云同步",
                store.syncEnabled,
                help = {
                    BottomSheet.showHelp(
                        activity,
                        "私人云同步",
                        "只同步山谷历史记录、删除墓碑与个人词典；绝不上传麦克风录音、API Key、模型或本地设置。关闭总开关后不会发出任何同步请求。",
                    )
                },
            ) { on ->
                store.syncEnabled = on
                if (on) SyncManager.clearAuthError()
                refreshSyncState()
                if (on && store.syncAuto && store.hasSyncToken) {
                    SyncManager.triggerNow(activity, manual = false)
                }
            }
            syncToggle = mToggle
            addView(masterRow)
            addView(UiKit.line(activity))

            val (autoRow, aToggle) = switchRow(activity, "自动同步", store.syncAuto) { on ->
                store.syncAuto = on
                refreshSyncState()
                if (on && store.syncEnabled && store.hasSyncToken) {
                    SyncManager.triggerNow(activity, manual = false)
                }
            }
            syncAutoToggle = aToggle
            addView(autoRow)
            addView(UiKit.line(activity))

            tokenState = UiKit.label(activity, "", UiKit.FS_BODY, R.color.muted).apply { setPadding(0, 0, activity.px(4), 0) }
            addView(UiKit.item(activity, "同步令牌", tokenState).apply {
                background = UiKit.ripple(activity)
                setOnClickListener { openSyncTokenSheet() }
            })
            addView(UiKit.line(activity))
            syncNowBtn = UiKit.pill(activity, "立即同步", primary = true) {
                if (!store.syncEnabled) {
                    syncStatusView.text = "请先开启云同步"
                    syncStatusView.setTextColor(activity.getColor(R.color.danger))
                    return@pill
                }
                if (!store.hasSyncToken) {
                    syncStatusView.text = "请先填写同步令牌"
                    syncStatusView.setTextColor(activity.getColor(R.color.danger))
                    return@pill
                }
                syncNowBtn.isEnabled = false
                syncStatusView.text = "正在同步…"
                syncStatusView.setTextColor(activity.getColor(R.color.muted))
                SyncManager.triggerNow(activity, manual = true, cloudOnly = true) {
                    syncNowBtn.isEnabled = true
                    refreshSyncState()
                }
            }
            val statusRow = UiKit.row(activity).apply {
                minimumHeight = activity.px(56)
                setPadding(activity.px(16), activity.px(10), activity.px(14), activity.px(10))
                syncStatusView = UiKit.numLabel(activity, "未同步", UiKit.FS_HINT, R.color.muted, weight = 400)
                addView(syncStatusView, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(10) })
                addView(syncNowBtn)
            }
            addView(statusRow)
        })

        // 3. 悬浮球与外观
        page.addView(sectionLabel("悬浮球与外观"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            val (onlyRow, _) = switchRow(activity, "打字时才出现悬浮球", store.onlyWhileTyping) {
                store.onlyWhileTyping = it
            }
            addView(onlyRow)
            addView(UiKit.line(activity))
            val themeIdx = when (store.themeMode) {
                "light" -> 0
                "dark" -> 1
                else -> 2
            }
            addView(UiKit.item(activity, "外观", Segment(activity, listOf("浅色", "深色", "系统"), themeIdx, compact = true) { idx ->
                val mode = when (idx) {
                    0 -> "light"
                    1 -> "dark"
                    else -> "system"
                }
                store.themeMode = mode
                UiKit.applyThemeMode(activity, mode)
            }))
        })

        // 4. 识别模型与性能
        page.addView(sectionLabel("识别模型与性能"), UiKit.wide(activity, top = 16, bottom = 6))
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
                setLineSpacing(0f, 1.3f)
                setPadding(activity.px(16), activity.px(14), activity.px(16), activity.px(14))
            }
            addView(box, UiKit.wide(activity))
        })

        return ScrollView(activity).apply {
            isFillViewport = true
            clipToPadding = false
            overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
            setOnScrollChangeListener { _, _, _, _, _ -> onContentScrolled() }
            addView(page)
        }
    }

    private fun sectionLabel(title: String) = UiKit.label(activity, title, UiKit.FS_META, R.color.muted, bold = true).apply {
        setPadding(activity.px(4), 0, 0, 0)
    }

    fun refresh(model: ModelDownload.Now) {
        UiKit.populateSetupBanner(activity, setupBox, model, onRestartModel)
        val missing = UiKit.missingStepCount(activity, model)
        readyTag.text = if (missing == 0) "已就绪" else "还差 $missing 步"
        readyTag.setTextColor(activity.getColor(if (missing == 0) R.color.accent_ink_soft else R.color.danger))
        (readyTag.background as? android.graphics.drawable.GradientDrawable)?.setColor(
            activity.getColor(if (missing == 0) R.color.accent_soft else R.color.danger_soft),
        )

        keyState.text = if (!store.hasApiKey) "未填  ›" else "已保存  ›"
        tokenState.text = if (!store.hasSyncToken) "未填  ›" else "已保存  ›"
        syncToggle.setChecked(store.syncEnabled)
        syncAutoToggle.setChecked(store.syncAuto)

        modelBox.removeAllViews()
        modelBox.addView(UiKit.modelRow(activity, model, onRestartModel))
        modelBox.addView(UiKit.line(activity))
        val (keepRow, _) = switchRow(
            activity,
            "模型常驻内存",
            store.keepModelLoaded,
            help = {
                BottomSheet.showHelp(
                    activity,
                    "模型常驻内存",
                    "开启后识别模型在服务启动时自动预热。系统可能暂时换出部分数据，山谷会在录音时按需预读。\n\n关闭后，10 分钟不用会自动释放约 1.8 GB 内存，下次开口需重新冷装载（8 核并行约 3.4 秒）。",
                )
            },
        ) { on ->
            store.keepModelLoaded = on
            if (on && model.state == ModelDownload.State.READY) {
                Core.preloadIfIdle(activity)
            } else if (!on) {
                Core.rest(activity)
            }
        }
        modelBox.addView(keepRow)
        modelBox.addView(UiKit.line(activity))

        runtimeStateView = UiKit.numLabel(activity, "检测中…", UiKit.FS_META, R.color.muted, weight = 400)
        runtimeActionView = UiKit.textAction(activity, "", R.color.accent_ink_soft).apply {
            visibility = View.GONE
        }
        val runtimeEnd = UiKit.row(activity).apply {
            addView(runtimeStateView)
            addView(runtimeActionView, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                marginStart = activity.px(4)
            })
        }
        modelBox.addView(UiKit.item(activity, "运行状态", runtimeEnd))
        modelBox.addView(UiKit.line(activity))

        memStateView = UiKit.numLabel(activity, "—", UiKit.FS_META, R.color.ink, weight = 500)
        modelBox.addView(UiKit.item(activity, "内存占用", memStateView))
        modelBox.addView(UiKit.line(activity))

        accelStateView = UiKit.numLabel(activity, "—", UiKit.FS_META, R.color.muted, weight = 500)
        modelBox.addView(UiKit.item(activity, "加速引擎", accelStateView))
        val t = Core.lastTiming
        if (t != null) {
            modelBox.addView(UiKit.line(activity))
            val summary = buildString {
                append("录音 ").append(fmtSec(t.audioMs))
                append(" · 识别 ").append(fmtSec(t.asrMs))
                if (t.loadMs > 0) append("（冷装载 ").append(fmtSec(t.loadMs)).append("）")
                if (t.polishMs > 0) append(" · 整理 ").append(fmtSec(t.polishMs))
                append(" · 停麦后共 ").append(fmtSec(t.commitDispatchMs))
                append(" · 读回 ").append(
                    when (t.readbackStatus) {
                        "verified" -> "已核实"
                        "unreadable" -> "不可读回"
                        "rejected" -> "拒收"
                        "no_input" -> "无输入框"
                        "secret_blocked" -> "密码框"
                        "switched_input" -> "输入框已切换"
                        "error" -> "识别出错"
                        "empty" -> "未检测到语音"
                        else -> "未核实"
                    },
                )
            }
            timingDetailView = UiKit.numLabel(activity, summary, UiKit.FS_META, R.color.muted, weight = 400).apply {
                setPadding(activity.px(16), activity.px(10), activity.px(16), activity.px(12))
                setLineSpacing(0f, 1.3f)
            }
            modelBox.addView(timingDetailView)
        }
        refreshModelRuntime()
        refreshSyncState()
        modelBox.post { onContentScrolled() }
    }

    private fun fmtSec(ms: Long): String = String.format(Locale.US, "%.2fs", ms / 1000.0)

    private fun fmtMem(mb: Int): String = if (mb >= 1024) {
        String.format(Locale.US, "%.2f GB", mb / 1024.0)
    } else {
        "$mb MB"
    }

    fun refreshRuntimeSoon() {
        main.removeCallbacks(pollRuntime)
        main.postDelayed(pollRuntime, 350L)
    }

    private fun refreshModelRuntime() {
        main.removeCallbacks(pollRuntime)
        io.execute {
            val raw = runCatching { Core.modelRuntimeState() }.getOrDefault("{}")
            val o = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
            val st = o.optString("state", "unloaded")
            val loadMs = o.optLong("last_load_ms", 0L)
            val accel = o.optString("accel")
            val (pssMb, rssMb) = runCatching { Core.processMemoryMb() }.getOrDefault(0 to 0)
            val memMb = if (pssMb > 0) pssMb else rssMb
            val label = when (st) {
                "loaded" -> if (loadMs > 0) "已加载 · 上次 ${fmtSec(loadMs)}" else "已加载"
                "loading" -> "正在并行装载…"
                else -> "未装载"
            }
            val memText = if (memMb > 0) {
                val suffix = if (st == "loaded") "（含模型）" else "（待机）"
                "${fmtMem(memMb)}$suffix"
            } else {
                "—"
            }
            activity.runOnUiThread {
                if (::runtimeStateView.isInitialized) runtimeStateView.text = label
                if (::runtimeActionView.isInitialized) {
                    when (st) {
                        "loaded" -> {
                            runtimeActionView.visibility = View.VISIBLE
                            runtimeActionView.text = "释放"
                            runtimeActionView.setTextColor(activity.getColor(R.color.muted))
                            runtimeActionView.setOnClickListener {
                                runtimeStateView.text = "正在释放…"
                                runtimeActionView.visibility = View.GONE
                                Core.releaseNow { refreshModelRuntime() }
                            }
                        }
                        "unloaded" -> {
                            if (Core.model(activity) != null) {
                                runtimeActionView.visibility = View.VISIBLE
                                runtimeActionView.text = "立即预热"
                                runtimeActionView.setTextColor(activity.getColor(R.color.accent_ink_soft))
                                runtimeActionView.setOnClickListener {
                                    runtimeStateView.text = "正在并行装载…"
                                    runtimeActionView.visibility = View.GONE
                                    Core.warm(activity)
                                    main.postDelayed(pollRuntime, 600L)
                                }
                            } else {
                                runtimeActionView.visibility = View.GONE
                            }
                        }
                        else -> runtimeActionView.visibility = View.GONE
                    }
                }
                if (::memStateView.isInitialized) memStateView.text = memText
                if (::accelStateView.isInitialized) {
                    accelStateView.text = accel.ifEmpty { "KleidiAI SME2（装载后生效）" }
                    accelStateView.setTextColor(activity.getColor(if (st == "loaded") R.color.ink else R.color.muted))
                }
                if (st == "loading" && root.isAttachedToWindow) {
                    main.postDelayed(pollRuntime, 900L)
                }
            }
        }
    }

    private val refreshAfterQuota = Runnable {
        if (!activity.isDestroyed) refreshSyncState()
    }

    private fun refreshLan() {
        val paired = store.paired
        val last = store.lanLast
        pairButton.text = if (paired) "解除配对" else "扫码配对"
        localSync.visibility = if (paired) View.VISIBLE else View.GONE
        localSync.isEnabled = !SyncManager.syncing
        lanStatus.text = when {
            !paired -> "同一 Wi-Fi 下与电脑直接同步历史和词典"
            last > 0L -> "上次直连 " + SimpleDateFormat("M月d日 HH:mm:ss", Locale.CHINA).format(Date(last))
            store.syncEnabled -> "电脑已配对 · 直连不可用时走云端"
            else -> "电脑已配对 · 等待直连"
        }
    }

    fun refreshSyncState() {
        refreshLan()
        io.execute {
            Core.ensureStoreSync(activity)
            val raw = runCatching { Core.syncState() }.getOrDefault("{}")
            val o = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
            val lastAt = o.optLong("last_sync_at", 0L)
            val lastErr = o.optString("last_error")
            val pending = o.optLong("pending", 0L)
            val retryAt = o.optLong("retry_at")
            activity.runOnUiThread {
                val waiting = store.syncEnabled && retryAt > System.currentTimeMillis()
                val (text, isErr) = when {
                    SyncManager.syncing -> "正在同步…" to false
                    !store.syncEnabled -> "云同步已关闭" to false
                    !store.hasSyncToken -> "请先填写同步令牌" to true
                    SyncManager.authFailed -> "令牌不对，请更新同步令牌后重试" to true
                    waiting -> {
                        val time = SimpleDateFormat("M月d日 HH:mm", Locale.CHINA).format(Date(retryAt))
                        val action = if (store.syncAuto) "后自动续传" else "后可手动同步"
                        "今日额度已用完 · 待传 $pending 条\n$time$action" to false
                    }
                    lastErr.isNotEmpty() -> {
                        val extra = if (pending > 0) " · 待传 $pending 条" else ""
                        "$lastErr$extra" to true
                    }
                    lastAt > 0L -> {
                        val fmt = SimpleDateFormat("M月d日 HH:mm", Locale.CHINA).format(Date(lastAt))
                        val extra = if (pending > 0) " · 待传 $pending 条" else ""
                        val modeNote = if (!store.syncAuto) "（仅手动）" else ""
                        "上次同步 $fmt$extra$modeNote" to false
                    }
                    else -> "尚未同步${if (pending > 0) " · 待传 $pending 条" else ""}" to false
                }
                syncStatusView.text = text
                syncStatusView.setTextColor(activity.getColor(if (isErr) R.color.danger else R.color.muted))
                syncNowBtn.isEnabled = !SyncManager.syncing && !waiting
                syncNowBtn.text = if (waiting) "等待恢复" else "立即同步"
                syncNowBtn.alpha = if (waiting) 0.55f else 1f
                syncStatusView.removeCallbacks(refreshAfterQuota)
                if (waiting && syncStatusView.isAttachedToWindow) {
                    syncStatusView.postDelayed(refreshAfterQuota, (retryAt - System.currentTimeMillis()).coerceAtLeast(1L))
                }
            }
        }
    }

    private fun openApiPanel() {
        BottomSheet(activity, "DeepSeek 接口与测速") { _, body ->
            val infoCard = UiKit.well(activity, radiusDp = 14)
            infoCard.addView(UiKit.item(activity, "模型", UiKit.label(activity, "deepseek-flash", UiKit.FS_HINT, R.color.muted)))
            infoCard.addView(UiKit.line(activity))
            val curKeyLabel = UiKit.numLabel(activity, maskKey(store.apiKey), UiKit.FS_HINT, R.color.muted)
            infoCard.addView(UiKit.item(activity, "当前密钥", curKeyLabel))
            body.addView(infoCard, UiKit.wide(activity, bottom = 12))

            val keyInput = EditText(activity).apply {
                inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
                hint = if (!store.hasApiKey) "输入 sk-… 密钥" else "输入新密钥以替换"
                textSize = UiKit.FS_BODY
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.faint))
                background = UiKit.shape(activity, R.color.surface_high, 14, stroke = false)
                setPadding(activity.px(14), activity.px(12), activity.px(14), activity.px(12))
                isSingleLine = true
            }
            body.addView(keyInput, UiKit.wide(activity, bottom = 10))

            val statusView = UiKit.label(activity, "尚未测试（连通测试仅测短请求往返，不代表完整识别上屏耗时）", UiKit.FS_META, R.color.muted).apply {
                setLineSpacing(0f, 1.3f)
            }
            body.addView(statusView, UiKit.wide(activity, bottom = 14))

            var testing = false
            val testBtn = UiKit.pill(activity, "测试连通", primary = true) {}
            val saveBtn = UiKit.pill(activity, "保存密钥") {}
            val delBtn = UiKit.pill(activity, "删除", danger = true) {}
            delBtn.visibility = if (store.hasApiKey) View.VISIBLE else View.GONE

            keyInput.addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
                override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {
                    if (!testing) {
                        statusView.text = "配置已变动，请重新测试"
                        statusView.setTextColor(activity.getColor(R.color.muted))
                    }
                }
                override fun afterTextChanged(s: Editable?) = Unit
            })

            saveBtn.setOnClickListener {
                val entered = keyInput.text.toString().trim()
                if (entered.isEmpty()) {
                    statusView.text = "请输入新的密钥后再保存"
                    statusView.setTextColor(activity.getColor(R.color.danger))
                    return@setOnClickListener
                }
                store.apiKey = entered
                keyInput.setText("")
                curKeyLabel.text = maskKey(store.apiKey)
                keyState.text = "已保存  ›"
                delBtn.visibility = View.VISIBLE
                statusView.text = "密钥已加密保存，可点击「测试连通」验证"
                statusView.setTextColor(activity.getColor(R.color.accent_ink_soft))
            }

            delBtn.setOnClickListener {
                store.apiKey = ""
                keyInput.setText("")
                curKeyLabel.text = maskKey("")
                keyState.text = "未填  ›"
                delBtn.visibility = View.GONE
                statusView.text = "已删除保存的密钥"
                statusView.setTextColor(activity.getColor(R.color.muted))
            }

            testBtn.setOnClickListener {
                if (testing) return@setOnClickListener
                val keyToTest = keyInput.text.toString().trim().ifEmpty { store.apiKey }
                if (keyToTest.isEmpty()) {
                    statusView.text = "请先填写 DeepSeek Key"
                    statusView.setTextColor(activity.getColor(R.color.danger))
                    return@setOnClickListener
                }
                testing = true
                testBtn.isEnabled = false
                testBtn.text = "测试中…"
                statusView.text = "正在测试与 DeepSeek 的连通性…"
                statusView.setTextColor(activity.getColor(R.color.muted))
                io.execute {
                    val raw = runCatching {
                        Core.testApi("https://api.deepseek.com", keyToTest, "deepseek-flash")
                    }.getOrDefault("""{"ok":false,"message":"测试异常"}""")
                    val o = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
                    val ok = o.optBoolean("ok", false)
                    val ms = o.optLong("ms", 0L)
                    val msg = o.optString("message").ifEmpty { if (ok) "连通正常（$ms ms）" else "测试失败" }
                    activity.runOnUiThread {
                        testing = false
                        testBtn.isEnabled = true
                        testBtn.text = "测试连通"
                        statusView.text = if (ok) "连通正常 · $ms ms" else msg
                        statusView.setTextColor(activity.getColor(if (ok) R.color.accent_ink_soft else R.color.danger))
                    }
                }
            }

            body.addView(
                UiKit.row(activity).apply {
                    addView(delBtn)
                    addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                    addView(saveBtn)
                    addView(
                        testBtn,
                        LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(8) },
                    )
                },
            )
        }.show()
    }

    private fun maskKey(k: String): String {
        if (k.isBlank()) return "未填写"
        if (k.length <= 8) return "已保存（****）"
        return "${k.take(5)}••••${k.takeLast(4)}"
    }

    private fun openSyncTokenSheet() {
        BottomSheet(activity, "同步令牌") { sheet, body ->
            body.addView(
                UiKit.label(activity, "令牌通过系统密钥库加密保存，只用于你的私人同步服务。", UiKit.FS_META, R.color.muted),
                UiKit.wide(activity, bottom = 12),
            )
            val input = EditText(activity).apply {
                inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
                hint = if (!store.hasSyncToken) "输入云同步私人令牌" else "已加密保存，输入新的会替换"
                textSize = UiKit.FS_BODY
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.faint))
                background = UiKit.shape(activity, R.color.surface_high, 14, stroke = false)
                setPadding(activity.px(14), activity.px(12), activity.px(14), activity.px(12))
                isSingleLine = true
            }
            body.addView(input, UiKit.wide(activity, bottom = 14))
            val errView = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
                visibility = View.GONE
            }
            body.addView(errView, UiKit.wide(activity, bottom = 8))

            body.addView(
                UiKit.row(activity).apply {
                    if (store.hasSyncToken) {
                        addView(UiKit.pill(activity, "清空", danger = true) {
                            store.syncToken = ""
                            SyncManager.clearAuthError()
                            tokenState.text = "未填  ›"
                            refreshSyncState()
                            sheet.dismiss()
                        })
                    }
                    addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                    addView(UiKit.pill(activity, "保存", primary = true) {
                        val value = input.text.toString().trim()
                        if (value.isEmpty()) {
                            errView.text = "请输入同步令牌"
                            errView.visibility = View.VISIBLE
                            return@pill
                        }
                        store.syncToken = value
                        SyncManager.clearAuthError()
                        tokenState.text = "已保存  ›"
                        if (store.syncEnabled) SyncManager.triggerNow(activity, manual = true)
                        refreshSyncState()
                        sheet.dismiss()
                    })
                },
            )
        }.show()
    }
}
