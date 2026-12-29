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
 * - 在「识别模型与性能」中提供实时进程内存占用（与开发者选项同口径 PSS）、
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
    private lateinit var lanStatus: TextView
    private lateinit var lanStatusDot: View
    private lateinit var pairButton: TextView
    private lateinit var localSync: TextView
    private var lanAsrRow: View? = null
    private var lastBackendView: TextView? = null
    private lateinit var a11yStateView: TextView
    private lateinit var batteryStateView: TextView
    private var batteryRow: LinearLayout? = null
    private lateinit var notifStateView: TextView
    private var trialHint: TextView? = null
    val scanner = PairScanner(activity, io) { qr ->
        val host = qr.getJSONArray("hosts").getString(0)
        BottomSheet.showConfirm(
            activity, "与这台电脑配对？",
            "确认这是你电脑山谷显示的二维码（$host）。配对后会双向同步历史和词典，不传录音与密钥。",
            "配对并同步", danger = false,
        ) {
            lanStatus.text = "正在连接电脑…"
            lanStatus.setTextColor(activity.getColor(R.color.muted))
            SyncManager.pair(activity, qr) { outcome ->
                if (!activity.isDestroyed) {
                    refreshSyncState()
                    if (outcome !is LanOutcome.Success) {
                        val msg = when (outcome) {
                            LanOutcome.NoWifi, LanOutcome.PcOffline -> "请确认手机与电脑连接同一 Wi-Fi，电脑上的山谷正在运行，并重新生成配对码。"
                            is LanOutcome.PinMismatch -> "电脑身份校验未通过，请重新扫码。"
                            is LanOutcome.Failed -> outcome.message
                            LanOutcome.Unpaired -> "配对码已失效，请重新生成配对码。"
                            is LanOutcome.Success -> ""
                        }
                        BottomSheet.showHelp(activity, "未能完成配对", msg)
                    }
                }
            }
        }
    }
    private lateinit var modelBox: LinearLayout
    private lateinit var runtimeStateView: TextView
    private lateinit var runtimeActionView: TextView
    private lateinit var memStateView: TextView
    private lateinit var accelStateView: TextView
    private var lastTimingSummary: String = ""

    private var active = false

    fun setActive(value: Boolean) {
        active = value
        if (!active) main.removeCallbacks(pollRuntime)
    }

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
            addView(UiKit.pageTitle(activity, "设置"))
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
            addView(UiKit.item(activity, "DeepSeek 接口与测速", keyState, showChevron = true).apply {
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
                        "仅在「整理」模式下于后台读取当前窗口可见文字与光标上下文，用于辅助纠正专名和同音词。\n\n密码框不读；包含密码、密钥、验证码或链接的行会自动过滤；屏幕原文只在内存中临时使用，绝不写盘、不进历史也不会同步到电脑。",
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

        // 2. 电脑直连
        page.addView(sectionLabel("电脑直连"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            lanStatus = UiKit.numLabel(activity, "", UiKit.FS_HINT, R.color.muted, weight = 400).apply {
                setLineSpacing(0f, 1.3f)
            }
            lanStatusDot = View(activity).apply {
                background = UiKit.shape(activity, R.color.muted, AlightGlass.PILL_RADIUS_DP, stroke = false)
            }
            addView(UiKit.row(activity).apply {
                setPadding(activity.px(16), activity.px(12), activity.px(16), activity.px(4))
                addView(lanStatusDot, LinearLayout.LayoutParams(activity.px(8), activity.px(8)).apply { marginEnd = activity.px(8) })
                addView(lanStatus, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            })
            val actions = UiKit.row(activity).apply {
                setPadding(activity.px(14), activity.px(8), activity.px(14), activity.px(12))
            }
            pairButton = UiKit.pill(activity, "扫码配对") {
                if (!store.paired) scanner.show() else {
                    BottomSheet.showConfirm(activity, "解除电脑配对？", "仅移除本机连接凭据，保留两端全部历史与词典。", "解除配对") {
                        SyncManager.unpair(activity)
                        refreshSyncState()
                    }
                }
            }
            localSync = UiKit.pill(activity, "立即同步", primary = true) {
                localSync.isEnabled = false
                lanStatus.text = "正在同步…"
                lanStatus.setTextColor(activity.getColor(R.color.muted))
                SyncManager.triggerNow(activity, manual = true) { outcome ->
                    if (!activity.isDestroyed) {
                        refreshSyncState()
                        when (outcome) {
                            LanOutcome.Unpaired -> BottomSheet.showHelp(
                                activity,
                                "电脑端已解除配对",
                                "请先点「解除配对」，再扫描电脑山谷的新二维码重新配对。",
                            )
                            is LanOutcome.PinMismatch -> BottomSheet.showHelp(
                                activity,
                                "电脑身份不匹配",
                                "当前设备证书指纹与已配对电脑不一致，已拒绝连接。",
                            )
                            else -> Unit
                        }
                    }
                }
            }
            actions.addView(pairButton, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            actions.addView(localSync, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = activity.px(10) })
            addView(actions)
            val (asrLanRow, _) = switchRow(activity, "同 Wi-Fi 借用电脑显卡识别", store.lanAsr) { store.lanAsr = it }
            asrLanRow.visibility = if (store.paired) View.VISIBLE else View.GONE
            lanAsrRow = asrLanRow
            addView(UiKit.line(activity))
            addView(asrLanRow)
            renderLanStatus(pending = 0L)
        })

        // 3. 悬浮球与外观
        page.addView(sectionLabel("悬浮球与外观"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            a11yStateView = UiKit.label(activity, "", UiKit.FS_BODY, R.color.muted).apply { setPadding(0, 0, activity.px(4), 0) }
            addView(UiKit.item(activity, "悬浮球无障碍服务", a11yStateView, showChevron = true).apply {
                background = UiKit.ripple(activity)
                setOnClickListener { BallAlert.openAccessibilitySettings(activity) }
            })
            addView(UiKit.line(activity))
            batteryStateView = UiKit.label(activity, "", UiKit.FS_BODY, R.color.muted).apply { setPadding(0, 0, activity.px(4), 0) }
            val batItem = UiKit.item(
                activity,
                "后台无限制运行",
                batteryStateView,
                showChevron = true,
            ).apply {
                background = UiKit.ripple(activity)
                setOnClickListener { BallAlert.openBatteryWhitelist(activity) }
            }
            batteryRow = batItem
            addView(batItem)
            addView(UiKit.line(activity))
            notifStateView = UiKit.label(activity, "", UiKit.FS_BODY, R.color.muted).apply { setPadding(0, 0, activity.px(4), 0) }
            addView(UiKit.item(
                activity,
                "无障碍掉线提醒",
                notifStateView,
                showChevron = true,
            ).apply {
                background = UiKit.ripple(activity)
                setOnClickListener {
                    if (!BallAlert.hasNotificationPermission(activity)) {
                        activity.requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), BallAlert.REQ_NOTIFICATIONS)
                    } else {
                        val intent = android.content.Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
                            putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, activity.packageName)
                        }
                        runCatching { activity.startActivity(intent) }
                    }
                }
            })
            addView(UiKit.line(activity))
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
            val hint = UiKit.label(activity, "悬浮球无障碍未运行，点此开启后再试说 ›", UiKit.FS_META, R.color.amber_ink, bold = true).apply {
                setPadding(activity.px(16), activity.px(10), activity.px(16), activity.px(10))
                background = UiKit.ripple(activity, R.color.amber_soft, radiusDp = 12)
                visibility = View.GONE
                setOnClickListener { BallAlert.openAccessibilitySettings(activity) }
            }
            trialHint = hint
            addView(hint, UiKit.wide(activity, top = 6, bottom = 6).apply { marginStart = activity.px(12); marginEnd = activity.px(12) })
            box.setOnFocusChangeListener { _, hasFocus -> if (hasFocus) updateTrialHint() }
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
        UiKit.populateSetupBanner(activity, setupBox, model)
        val missing = UiKit.missingStepCount(activity, model)
        readyTag.text = if (missing == 0) "已就绪" else "还差 $missing 步"
        readyTag.setTextColor(activity.getColor(if (missing == 0) R.color.accent_ink_soft else R.color.danger))
        (readyTag.background as? android.graphics.drawable.GradientDrawable)?.setColor(
            activity.getColor(if (missing == 0) R.color.accent_soft else R.color.danger_soft),
        )

        keyState.text = if (!store.hasApiKey) "未填" else "已保存"
        when (BallAlert.checkA11yState(activity)) {
            A11yState.RUNNING -> {
                a11yStateView.text = "运行中"
                a11yStateView.setTextColor(activity.getColor(R.color.accent_ink_soft))
            }
            A11yState.FAULTED -> {
                a11yStateView.text = "已掉线，去恢复"
                a11yStateView.setTextColor(activity.getColor(R.color.danger))
            }
            A11yState.DISABLED -> {
                a11yStateView.text = "未开启"
                a11yStateView.setTextColor(activity.getColor(R.color.danger))
            }
        }
        val batOk = BallAlert.isBatteryUnrestricted(activity)
        val fullBg = BallAlert.isFullBackgroundAllowed(activity)
        when {
            batOk && fullBg -> {
                batteryStateView.text = "完全无限制"
                batteryStateView.setTextColor(activity.getColor(R.color.accent_ink_soft))
                batteryRow?.setOnClickListener { BallAlert.openAppDetailsSettings(activity) }
            }
            batOk -> {
                batteryStateView.text = "去应用详情"
                batteryStateView.setTextColor(activity.getColor(R.color.amber_ink))
                batteryRow?.setOnClickListener { BallAlert.openAppDetailsSettings(activity) }
            }
            else -> {
                batteryStateView.text = "去允许"
                batteryStateView.setTextColor(activity.getColor(R.color.amber_ink))
                batteryRow?.setOnClickListener { BallAlert.openBatteryWhitelist(activity) }
            }
        }
        val notifOk = BallAlert.hasNotificationPermission(activity)
        notifStateView.text = if (notifOk) "已开启" else "去开启"
        notifStateView.setTextColor(activity.getColor(if (notifOk) R.color.accent_ink_soft else R.color.muted))

        modelBox.removeAllViews()
        val tier = store.modelTier
        modelBox.addView(UiKit.item(
            activity,
            "识别模型",
            Segment(activity, listOf("极速", "满血"), if (tier == "fast") 0 else 1, compact = true) { idx ->
                val next = if (idx == 0) "fast" else "full"
                if (store.modelTier != next) {
                    store.modelTier = next
                    onRestartModel(false)
                }
            },
        ))
        modelBox.addView(UiKit.line(activity))
        modelBox.addView(UiKit.modelRow(activity, model, onRestartModel))
        modelBox.addView(UiKit.line(activity))
        lastBackendView = UiKit.numLabel(activity, "", UiKit.FS_META, R.color.ink, weight = 500)
        renderBackend(Core.lastTiming)
        modelBox.addView(UiKit.item(activity, "识别来源", lastBackendView!!))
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
        modelBox.addView(UiKit.item(activity, "运行状态", runtimeEnd).apply {
            background = UiKit.ripple(activity)
            setOnClickListener {
                BottomSheet.showHelp(
                    activity,
                    "模型与上次听写耗时",
                    lastTimingSummary.ifEmpty { "键盘弹出时后台 8 核并行预热，收起闲置 3 分钟或锁屏 30 秒自动释放。" },
                )
            }
        })
        modelBox.addView(UiKit.line(activity))

        memStateView = UiKit.numLabel(activity, "未检测", UiKit.FS_META, R.color.ink, weight = 500)
        modelBox.addView(UiKit.item(activity, "内存占用", memStateView))
        modelBox.addView(UiKit.line(activity))

        accelStateView = UiKit.numLabel(activity, "未检测", UiKit.FS_META, R.color.muted, weight = 500)
        modelBox.addView(UiKit.item(activity, "加速引擎", accelStateView))
        val t = Core.lastTiming
        if (t != null) {
            modelBox.addView(UiKit.line(activity))
            val summary = buildString {
                append("录音 ").append(fmtSec(t.audioMs))
                append("\n识别 ").append(fmtSec(t.asrMs))
                when (t.asrBackend) {
                    "lan_pc" -> append("（电脑显卡协同）")
                    "local_fast", "local_qwen3" -> append("（本机极速模型）")
                }
                if (t.loadMs > 0) append("（冷装载 ").append(fmtSec(t.loadMs)).append("）")
                if (t.polishMs > 0) append("\n整理 ").append(fmtSec(t.polishMs))
                append("\n停麦后共 ").append(fmtSec(t.commitDispatchMs))
                append("\n读回 ").append(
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
            lastTimingSummary = summary
        } else {
            lastTimingSummary = ""
        }
        updateTrialHint()
        refreshModelRuntime()
        refreshSyncState()
        modelBox.post { onContentScrolled() }
    }

    private fun updateTrialHint() {
        val hint = trialHint ?: return
        hint.visibility = if (BallAlert.checkA11yState(activity) == A11yState.RUNNING) View.GONE else View.VISIBLE
    }

    private fun renderBackend(t: Core.StageTiming?) {
        val view = lastBackendView ?: return
        val lan = t?.asrBackend == "lan_pc"
        view.text = when (t?.asrBackend) {
            "lan_pc" -> "借用电脑显卡（Cohere 2.0）"
            "local_sme2" -> "手机本地（满血 Cohere 2.0）"
            "local_fast", "local_qwen3" -> "手机本地（极速 Fun-ASR Nano）"
            else -> "尚未识别"
        }
        view.setTextColor(activity.getColor(if (lan) R.color.accent_ink_soft else R.color.ink))
        view.typeface = UiKit.weight(if (lan) 600 else 500)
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
        if (!active) return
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
                else -> "未装载 · 随键盘预热"
            }
            val memText = if (memMb > 0) {
                val suffix = if (st == "loaded") "（含模型）" else "（待机）"
                "${fmtMem(memMb)}$suffix"
            } else {
                "未检测"
            }
            activity.runOnUiThread {
                if (!active) return@runOnUiThread
                if (::runtimeStateView.isInitialized) {
                    runtimeStateView.text = label
                    runtimeStateView.setTextColor(
                        activity.getColor(if (st == "loaded") R.color.accent_ink_soft else R.color.muted),
                    )
                }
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
                renderBackend(Core.lastTiming)
                if (::accelStateView.isInitialized) {
                    if (st == "loaded") {
                        accelStateView.text = accel.ifEmpty { "已装载" }
                        accelStateView.setTextColor(activity.getColor(R.color.accent_ink_soft))
                        accelStateView.typeface = UiKit.weight(600)
                    } else {
                        accelStateView.text = if (st == "loading") "装载中…" else "KleidiAI SME2（装载后生效）"
                        accelStateView.setTextColor(activity.getColor(R.color.muted))
                        accelStateView.typeface = UiKit.weight(500)
                    }
                }
                // 停在设置页时轻量轮询：模型随键盘装载完成后，运行状态与加速引擎立刻转绿。
                if (active) {
                    main.removeCallbacks(pollRuntime)
                    main.postDelayed(pollRuntime, if (st == "loading") 700L else 2000L)
                }
            }
        }
    }

    private fun renderLanStatus(pending: Long) {
        val paired = store.paired
        lanAsrRow?.visibility = if (paired) View.VISIBLE else View.GONE
        val last = store.lanLast
        pairButton.text = if (paired) "解除配对" else "扫码配对"
        localSync.visibility = if (paired) View.VISIBLE else View.GONE
        localSync.isEnabled = !SyncManager.syncing
        val fmtLast = if (last > 0L) {
            "上次同步 " + SimpleDateFormat("M月d日 HH:mm", Locale.CHINA).format(Date(last))
        } else {
            ""
        }
        val pendingPart = if (pending > 0L) "待传 $pending 条" else ""

        val (text, isErr) = when {
            !paired -> "同一 Wi-Fi 下与电脑自动同步历史和词典" to false
            SyncManager.syncing -> "正在与电脑同步…" to false
            SyncManager.status == LanStatus.UNPAIRED_BY_PC -> "电脑端已解除配对，请重新扫码" to true
            SyncManager.status == LanStatus.PIN_MISMATCH -> "检测到电脑身份不匹配，已拒绝连接" to true
            SyncManager.status == LanStatus.SYNCED -> {
                val parts = listOf(fmtLast.ifEmpty { "已连接电脑" }, pendingPart).filter { it.isNotEmpty() }
                parts.joinToString("，") to false
            }
            else -> {
                // 不在家或电脑未开机属于正常状态，平和显示等待、上次同步时间与待传数量。
                val parts = listOf("等待回到家里的网络", fmtLast, pendingPart).filter { it.isNotEmpty() }
                parts.joinToString("，") to false
            }
        }
        lanStatus.text = text
        lanStatus.setTextColor(activity.getColor(if (isErr) R.color.danger else R.color.muted))
        val dotColor = when {
            isErr -> R.color.danger
            paired && (SyncManager.syncing || SyncManager.status == LanStatus.SYNCED) -> R.color.accent_ink_soft
            else -> R.color.faint
        }
        lanStatusDot.background = UiKit.shape(activity, dotColor, AlightGlass.PILL_RADIUS_DP, stroke = false)
    }

    fun refreshSyncState() {
        if (!store.paired) {
            renderLanStatus(pending = 0L)
            return
        }
        io.execute {
            Core.ensureStoreSync(activity)
            val raw = runCatching { Core.lanPendingCount() }.getOrDefault("{}")
            val pending = runCatching { JSONObject(raw).optLong("pending", 0L) }.getOrDefault(0L)
            activity.runOnUiThread {
                if (!activity.isDestroyed) renderLanStatus(pending)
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
                setHintTextColor(activity.getColor(R.color.muted))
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
                keyState.text = "已保存"
                delBtn.visibility = View.VISIBLE
                statusView.text = "密钥已加密保存，可点击「测试连通」验证"
                statusView.setTextColor(activity.getColor(R.color.accent_ink_soft))
            }

            delBtn.setOnClickListener {
                store.apiKey = ""
                keyInput.setText("")
                curKeyLabel.text = maskKey("")
                keyState.text = "未填"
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
}
