package local.valley.voice

import android.app.Activity
import android.app.StatusBarManager
import android.content.ComponentName
import android.content.Intent
import android.graphics.drawable.Icon
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.InputMethodManager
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
 * - 悬浮球放最上面，只给一个状态和一个修复按钮；
 * - 识别来源、内存、加速引擎和上次耗时收进「运行状态」一行，点开再看。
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
    private lateinit var cloudBox: LinearLayout
    private lateinit var lanStatus: TextView
    private lateinit var lanStatusDot: View
    private lateinit var pairButton: TextView
    private lateinit var localSync: TextView
    private var lanAsrRow: View? = null
    private var clipSyncRow: View? = null
    private val phoneRows = mutableListOf<View>()
    private var toggles: () -> Unit = {}
    private lateinit var ballState: TextView
    private lateinit var ballFix: TextView
    private lateinit var tileRow: View
    private lateinit var imeState: TextView
    private var trialHint: TextView? = null
    val scanner = PairScanner(activity, io) { qr ->
        val host = qr.getJSONArray("hosts").getString(0)
        BottomSheet.showConfirm(
            activity, "与这台电脑配对？",
            "确认这是你电脑山谷显示的二维码（$host）。配对后会双向同步历史、词典、剪贴板和录音纪要，听写录音与密钥。",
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
    private lateinit var runtimeSummary: TextView

    /** 「运行状态」弹层打开时才有。 */
    private var detail: RuntimeDetail? = null

    private class RuntimeDetail(val source: TextView, val state: TextView, val memory: TextView, val accel: TextView, val action: TextView)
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

        // 1. 悬浮球：最常出问题，放最上面，一个状态加一个按钮
        page.addView(sectionLabel("悬浮球"), UiKit.wide(activity, top = 14, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            ballState = UiKit.label(activity, "", UiKit.FS_BODY, R.color.muted)
            ballFix = UiKit.pill(activity, "修复", primary = true, heightDp = 34) {}
            val end = UiKit.row(activity).apply {
                addView(UiKit.iconButton(activity, "怎样让悬浮球不掉线", R.drawable.ic_help, sizeDp = 40, iconSizeDp = 18) {
                    BottomSheet.showHelp(
                        activity,
                        "让悬浮球不掉线",
                        "手机系统会清理后台，山谷被清掉后悬浮球就不见了。有两件事只能由你在系统里做：\n\n" +
                            "1. 打开最近任务，按住山谷的卡片，选「锁定」。\n2. 在系统的应用设置里允许山谷自启动。\n\n" +
                            "万一又掉了，点通知，或下拉面板里的「悬浮球」开关，就能恢复。山谷键盘在用时也会自动把它接回来。",
                    )
                })
                addView(ballState)
                addView(ballFix, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(10) })
            }
            addView(UiKit.item(activity, "悬浮球", end))
            addView(UiKit.line(activity))
            val (onlyRow, _) = switchRow(activity, "打字时才出现", store.onlyWhileTyping) {
                store.onlyWhileTyping = it
            }
            addView(onlyRow)
            tileRow = UiKit.column(activity).apply {
                addView(UiKit.line(activity))
                addView(UiKit.item(activity, "下拉快捷开关", UiKit.pill(activity, "添加", heightDp = 34) { addTile() }))
            }
            addView(tileRow)
        })

        // 2. 山谷键盘
        page.addView(sectionLabel("山谷键盘"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            imeState = UiKit.label(activity, "", UiKit.FS_BODY, R.color.muted).apply { setPadding(0, 0, activity.px(4), 0) }
            addView(UiKit.item(activity, "九键与语音键盘", imeState, showChevron = true).apply {
                background = UiKit.ripple(activity)
                setOnClickListener {
                    if (imeStatus() == 0) runCatching { activity.startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS)) }
                    else activity.getSystemService(InputMethodManager::class.java).showInputMethodPicker()
                }
            })
            addView(UiKit.line(activity))
            val lang = UiKit.label(activity, Lang.of(store.voiceLang).zh, UiKit.FS_BODY, R.color.muted).apply { setPadding(0, 0, activity.px(4), 0) }
            val (clipRow, _) = switchRow(activity, "剪贴板历史", store.clipHistory) { store.clipHistory = it }
            addView(clipRow)
            addView(UiKit.line(activity))
            addView(UiKit.item(activity, "说话翻译成", lang, showChevron = true).apply {
                background = UiKit.ripple(activity)
                setOnClickListener {
                    Lang.pick(activity, store.voiceLang) {
                        store.voiceLang = it.code
                        lang.text = it.zh
                    }
                }
            })
        })

        // 3. 识别与整理
        page.addView(sectionLabel("识别与整理"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            addView(UiKit.item(activity, "说完后", Segment(activity, listOf("原话", "整理"), if (store.deep) 1 else 0) {
                store.deep = it == 1
            }))
            addView(UiKit.line(activity))
            keyState = UiKit.label(activity, "", UiKit.FS_BODY, R.color.muted).apply { setPadding(0, 0, activity.px(4), 0) }
            addView(UiKit.item(activity, "DeepSeek 接口与测速", keyState, showChevron = true).apply {
                background = UiKit.ripple(activity)
                setOnClickListener { openApiPanel(deepSeek) }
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
                        "上屏后在 60 秒内观察同一个输入框（拼音组字期间不判断，停下 0.9 秒后提取）。当你把听错的专名改成正确写法时，山谷会自动记入词典并在悬浮球旁弹出 6 秒「撤销」条。拿不准的改动先不提示，30 天内再改一次才生效。\n\n换框、清空、进入密码框或开始新录音都会立刻停止观察。",
                    )
                },
            ) { store.learnAuto = it }
            addView(learnRow)
            addView(UiKit.line(activity))
            val (audioRow, _) = switchRow(
                activity,
                "保留最近 7 天录音",
                store.keepAudio,
                help = {
                    BottomSheet.showHelp(
                        activity,
                        "保留最近 7 天录音",
                        "听写的原始声音只存在这台手机的山谷里，不同步；只有云端识别接手时，才会把那一段发给阿里千问。满 7 天或总共超过 200 MB 时，自动删掉最旧的；删除一条历史，它的录音也一起删。\n\n在历史里点开一条手机记录，可以播放或导出录音。关掉后不再留新的，已有的到期自动删除。",
                    )
                },
            ) { store.keepAudio = it }
            addView(audioRow)
        })

        // 4. 电脑直连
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
            val (clipRow, _) = switchRow(activity, "和电脑互通剪贴板", store.clipSync) {
                store.clipSync = it
                if (it) ClipSync.soon(activity)
            }
            clipRow.visibility = asrLanRow.visibility
            clipSyncRow = clipRow
            addView(UiKit.line(activity))
            addView(clipRow)
            val (shotRow, shot) = switchRow(activity, "截图自动到电脑剪贴板", store.shots && Photos.granted(activity)) {
                store.shots = it
                if (it) askPhotos()
            }
            val (photoRow, photo) = switchRow(activity, "电脑上能看手机照片", store.photos && Photos.granted(activity)) {
                store.photos = it
                if (it) askPhotos()
            }
            val (noteRow, note) = switchRow(activity, "手机通知显示到电脑", store.notes && Notes.granted(activity)) {
                store.notes = it
                if (it && !Notes.granted(activity)) activity.startActivity(
                    Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS)
                        .putExtra(Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME, Notes.me(activity).flattenToString()),
                )
            }
            toggles = {
                shot.setChecked(store.shots && Photos.granted(activity))
                photo.setChecked(store.photos && Photos.granted(activity))
                note.setChecked(store.notes && Notes.granted(activity))
            }
            for (row in listOf(shotRow, photoRow, noteRow)) {
                row.visibility = clipRow.visibility
                phoneRows += row
                addView(UiKit.line(activity))
                addView(row)
            }
            renderLanStatus(pending = 0L)
        })

        // 5. 云端识别
        page.addView(sectionLabel("云端识别"), UiKit.wide(activity, top = 16, bottom = 6))
        cloudBox = UiKit.card(activity)
        page.addView(cloudBox)

        // 6. 识别模型
        page.addView(sectionLabel("识别模型"), UiKit.wide(activity, top = 16, bottom = 6))
        modelBox = UiKit.card(activity)
        page.addView(modelBox)

        // 7. 试说一句
        page.addView(sectionLabel("试说一句"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
            val box = EditText(activity).apply {
                Flag.watch(this)
                hint = "点这里打开键盘，点悬浮球或语音键说话，说完再点一下"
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

        // 8. 外观与版本
        page.addView(sectionLabel("外观与版本"), UiKit.wide(activity, top = 16, bottom = 6))
        page.addView(UiKit.card(activity).apply {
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
            addView(UiKit.line(activity))
            addView(UiKit.item(activity, "版本", UiKit.numLabel(activity, BuildConfig.VERSION_NAME, UiKit.FS_BODY, R.color.muted, weight = 400)))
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
        refreshBall()
        imeState.text = when (imeStatus()) {
            0 -> "去启用"
            1 -> "切换到山谷"
            else -> "使用中"
        }
        imeState.setTextColor(activity.getColor(if (imeStatus() == 2) R.color.accent_ink_soft else R.color.muted))

        refreshCloud()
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
        runtimeSummary = UiKit.numLabel(activity, "检测中…", UiKit.FS_META, R.color.muted, weight = 400)
        modelBox.addView(UiKit.item(activity, "运行状态", runtimeSummary, showChevron = true).apply {
            background = UiKit.ripple(activity)
            setOnClickListener { openRuntimePanel() }
        })
        val t = Core.lastTiming
        if (t != null) {
            val summary = buildString {
                append("录音 ").append(fmtSec(t.audioMs))
                append("\n识别 ").append(fmtSec(t.asrMs))
                when (t.asrBackend) {
                    "lan_pc" -> append("（电脑显卡协同）")
                    "cloud_qwen" -> append("（千问云端）")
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

    private fun refreshCloud() {
        cloudBox.removeAllViews()
        val modes = listOf("off", "auto", "always")
        cloudBox.addView(UiKit.item(
            activity,
            "什么时候用",
            Segment(activity, listOf("不用", "太慢时", "一直用"), modes.indexOf(store.cloudWhen).coerceAtLeast(0), compact = true) { idx ->
                if (store.cloudWhen != modes[idx]) {
                    store.cloudWhen = modes[idx]
                    cloudBox.postDelayed({ refreshCloud() }, 240)
                    if (idx > 0 && !store.hasAsrKey) openApiPanel(qwen)
                }
            },
        ))
        cloudBox.addView(UiKit.line(activity))
        val state = UiKit.label(activity, if (store.hasAsrKey) "已保存" else "未填", UiKit.FS_BODY, R.color.muted).apply {
            setPadding(0, 0, activity.px(4), 0)
        }
        cloudBox.addView(UiKit.item(activity, "千问接口与测速", state, showChevron = true).apply {
            background = UiKit.ripple(activity)
            setOnClickListener { openApiPanel(qwen) }
        })
        if (store.cloudWhen == "auto") {
            cloudBox.addView(UiKit.line(activity))
            val waits = listOf(1500, 1800, 2500)
            val near = waits.indices.minBy { kotlin.math.abs(waits[it] - store.cloudAfterMs) }
            cloudBox.addView(UiKit.item(
                activity,
                "等多久转云端",
                Segment(activity, listOf("1.5 秒", "1.8 秒", "2.5 秒"), near, compact = true) { store.cloudAfterMs = waits[it] },
            ))
        }
        cloudBox.addView(UiKit.line(activity))
        cloudBox.addView(UiKit.item(activity, "云端识别怎么工作", null, showChevron = true).apply {
            background = UiKit.ripple(activity)
            setOnClickListener {
                BottomSheet.showHelp(
                    activity,
                    "云端识别",
                    "「太慢时」平时仍用本机或电脑识别。松手后超过设定时间还没认出来，就把这段录音发给阿里千问，两边谁先好用谁，球上会写「转云端」。话说得越长，等得越久，30 秒的话会多等约 2 秒。「说完后」选了「原话」时不会自动联网。\n\n" +
                        "已经认出来、只是 DeepSeek 整理慢时，不发录音：再等一会儿，还没好就先给你原话。\n\n" +
                        "「一直用」每段都发给千问，连不上时退回本机模型。\n\n" +
                        "云端的字不经过 DeepSeek 整理，只按你的词典替换，快捷短语照常能用。Key 加密保存在这台手机上。",
                )
            }
        })
    }

    private fun updateTrialHint() {
        val hint = trialHint ?: return
        hint.visibility = if (BallAlert.checkA11yState(activity) == A11yState.RUNNING) View.GONE else View.VISIBLE
    }

    private fun backendName(t: Core.StageTiming?) = when (t?.asrBackend) {
        "lan_pc" -> "电脑显卡"
        "cloud_qwen" -> "千问云端"
        "local_sme2" -> "手机满血模型"
        "local_fast", "local_qwen3" -> "手机极速模型"
        else -> ""
    }

    private fun askPhotos() {
        if (!Photos.granted(activity)) activity.requestPermissions(arrayOf(Photos.PERMISSION), BallAlert.REQ_NOTIFICATIONS)
    }

    /** 给没给授权，开关都照实显示。 */
    fun refreshPhone() = toggles()

    /** 悬浮球只给一个结论：现在怎么样，以及点一下能修的那一件事。 */
    private fun refreshBall() {
        val a11y = BallAlert.checkA11yState(activity)
        var fix = "修复"
        val (text, color, run) = when {
            a11y == A11yState.FAULTED -> Triple("已掉线", R.color.danger) { BallAlert.openAccessibilitySettings(activity); Unit }
            a11y == A11yState.DISABLED -> Triple("未开启", R.color.danger) { BallAlert.openAccessibilitySettings(activity); Unit }
            !BallAlert.isBatteryUnrestricted(activity) -> Triple("容易被系统清理", R.color.amber_ink) { BallAlert.openBatteryWhitelist(activity) }
            !BallAlert.isFullBackgroundAllowed(activity) -> Triple("容易被系统清理", R.color.amber_ink) { BallAlert.openAppDetailsSettings(activity) }
            !BallAlert.hasNotificationPermission(activity) -> Triple("缺通知权限", R.color.amber_ink) {
                activity.requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), BallAlert.REQ_NOTIFICATIONS)
            }
            store.ballPaused -> {
                fix = "放出"
                Triple("已收起", R.color.muted) { store.ballPaused = false; refreshBall() }
            }
            else -> Triple("运行中", R.color.accent_ink_soft, null)
        }
        ballState.text = text
        ballState.setTextColor(activity.getColor(color))
        ballFix.text = fix
        ballFix.visibility = if (run == null) View.GONE else View.VISIBLE
        ballFix.setOnClickListener { run?.invoke() }
        tileRow.visibility = if (store.tileAdded) View.GONE else View.VISIBLE
    }

    private fun addTile() {
        activity.getSystemService(StatusBarManager::class.java).requestAddTileService(
            ComponentName(activity, BallTile::class.java), activity.getString(R.string.tile_name),
            Icon.createWithResource(activity, R.drawable.ic_mic), activity.mainExecutor,
        ) { got ->
            if (got == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ADDED || got == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED) {
                store.tileAdded = true
                refreshBall()
            }
        }
    }

    /** 0 没启用，1 启用了但没在用，2 正在用。 */
    private fun imeStatus(): Int {
        val imm = activity.getSystemService(InputMethodManager::class.java)
        if (imm.enabledInputMethodList.none { it.packageName == activity.packageName }) return 0
        val cur = Settings.Secure.getString(activity.contentResolver, Settings.Secure.DEFAULT_INPUT_METHOD).orEmpty()
        return if (cur.startsWith(activity.packageName + "/")) 2 else 1
    }

    private fun openRuntimePanel() {
        BottomSheet(activity, "识别运行状态") { _, body ->
            fun value() = UiKit.numLabel(activity, "", UiKit.FS_HINT, R.color.muted, weight = 500)
            val action = UiKit.pill(activity, "", heightDp = 40) {}
            val d = RuntimeDetail(value(), value(), value(), value(), action)
            val rows = UiKit.well(activity, radiusDp = 14)
            listOf("上次识别" to d.source, "模型" to d.state, "内存占用" to d.memory, "加速引擎" to d.accel).forEachIndexed { i, (name, view) ->
                if (i > 0) rows.addView(UiKit.line(activity))
                rows.addView(UiKit.item(activity, name, view))
            }
            body.addView(rows, UiKit.wide(activity, bottom = 12))
            if (lastTimingSummary.isNotEmpty()) {
                body.addView(UiKit.numLabel(activity, lastTimingSummary, UiKit.FS_HINT, R.color.muted, weight = 400).apply {
                    setLineSpacing(0f, 1.35f)
                }, UiKit.wide(activity, bottom = 12))
            }
            body.addView(action, UiKit.wide(activity))
            detail = d
            // 弹层关掉后视图离开窗口，轮询就不再更新它。
            action.addOnAttachStateChangeListener(object : View.OnAttachStateChangeListener {
                override fun onViewAttachedToWindow(v: View) = Unit
                override fun onViewDetachedFromWindow(v: View) {
                    if (detail === d) detail = null
                }
            })
            refreshModelRuntime()
        }.show()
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
                if (::runtimeSummary.isInitialized) {
                    runtimeSummary.text = listOf(
                        when (st) {
                            "loaded" -> "已加载"
                            "loading" -> "装载中"
                            else -> "待机"
                        },
                        if (memMb > 0) fmtMem(memMb) else "",
                    ).filter { it.isNotEmpty() }.joinToString(" · ")
                }
                detail?.let { d ->
                    d.source.text = backendName(Core.lastTiming).ifEmpty { "还没识别过" }
                    d.state.text = label
                    d.memory.text = memText
                    d.accel.text = if (st == "loaded") accel.ifEmpty { "已装载" } else "装载后显示"
                    d.action.visibility = if (st == "loading" || st == "unloaded" && Core.model(activity) == null) View.GONE else View.VISIBLE
                    d.action.text = if (st == "loaded") "释放内存" else "立即预热"
                    d.action.setOnClickListener {
                        d.action.visibility = View.GONE
                        if (st == "loaded") {
                            d.state.text = "正在释放…"
                            Core.releaseNow { refreshModelRuntime() }
                        } else {
                            d.state.text = "正在并行装载…"
                            Core.warm(activity)
                            main.postDelayed(pollRuntime, 600L)
                        }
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
        clipSyncRow?.visibility = if (paired) View.VISIBLE else View.GONE
        phoneRows.forEach { it.visibility = if (paired) View.VISIBLE else View.GONE }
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

    /** 一个要填 Key 的云端接口：DeepSeek 整理，或者千问识别。 */
    private class Api(
        val name: String,
        val model: String,
        val site: String,
        val get: () -> String,
        val set: (String) -> Unit,
        val test: (String) -> String,
    )

    private val deepSeek = Api("DeepSeek", Core.CLOUD_MODEL, "", { store.apiKey }, {
        store.apiKey = it
        keyState.text = if (store.hasApiKey) "已保存" else "未填"
    }) { Core.testApi(Core.API, it, Core.CLOUD_MODEL) }

    private val qwen = Api("千问", "qwen-audio-4-asr", "https://platform.qianwenai.com/home/api-keys", { store.asrKey }, {
        store.asrKey = it
        refreshCloud()
    }) {
        val o = JSONObject(Core.testCloud(it))
        val error = o.optString("error")
        o.put("ok", error.isEmpty()).put("message", error).toString()
    }

    private fun openApiPanel(api: Api) {
        BottomSheet(activity, "${api.name}接口与测速") { _, body ->
            val infoCard = UiKit.well(activity, radiusDp = 14)
            infoCard.addView(UiKit.item(activity, "模型", UiKit.label(activity, api.model, UiKit.FS_HINT, R.color.muted)))
            infoCard.addView(UiKit.line(activity))
            val curKeyLabel = UiKit.numLabel(activity, maskKey(api.get()), UiKit.FS_HINT, R.color.muted)
            infoCard.addView(UiKit.item(activity, "当前密钥", curKeyLabel))
            if (api.site.isNotEmpty()) {
                infoCard.addView(UiKit.line(activity))
                infoCard.addView(UiKit.item(activity, "去官网创建密钥", null, showChevron = true).apply {
                    background = UiKit.ripple(activity)
                    setOnClickListener {
                        activity.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(api.site)))
                    }
                })
            }
            body.addView(infoCard, UiKit.wide(activity, bottom = 12))

            val keyInput = EditText(activity).apply {
                inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
                hint = if (api.get().isEmpty()) "输入 sk-… 密钥" else "输入新密钥以替换"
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
            delBtn.visibility = if (api.get().isNotEmpty()) View.VISIBLE else View.GONE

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
                api.set(entered)
                keyInput.setText("")
                curKeyLabel.text = maskKey(entered)
                delBtn.visibility = View.VISIBLE
                statusView.text = "密钥已加密保存，可点击「测试连通」验证"
                statusView.setTextColor(activity.getColor(R.color.accent_ink_soft))
            }

            delBtn.setOnClickListener {
                api.set("")
                keyInput.setText("")
                curKeyLabel.text = maskKey("")
                delBtn.visibility = View.GONE
                statusView.text = "已删除保存的密钥"
                statusView.setTextColor(activity.getColor(R.color.muted))
            }

            testBtn.setOnClickListener {
                if (testing) return@setOnClickListener
                val keyToTest = keyInput.text.toString().trim().ifEmpty { api.get() }
                if (keyToTest.isEmpty()) {
                    statusView.text = "请先填写${api.name} Key"
                    statusView.setTextColor(activity.getColor(R.color.danger))
                    return@setOnClickListener
                }
                testing = true
                testBtn.isEnabled = false
                testBtn.text = "测试中…"
                statusView.text = "正在测试与${api.name}的连通性…"
                statusView.setTextColor(activity.getColor(R.color.muted))
                io.execute {
                    val raw = runCatching {
                        api.test(keyToTest)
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
