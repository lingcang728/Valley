package local.valley.voice

import android.Manifest
import android.app.Activity
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import java.util.concurrent.Executors

/**
 * 四页原生主界面：洞察 / 历史 / 词典 / 设置（底部导航，默认打开「历史」）。
 * 保持原生 View 零额外框架依赖；切页保留滚动位置与页面状态，仅在历史页停留时触发 15 秒云同步。
 */
class MainActivity : Activity(), SharedPreferences.OnSharedPreferenceChangeListener {
    private lateinit var store: Store
    private lateinit var download: ModelDownload
    private val io = Executors.newSingleThreadExecutor { r -> Thread(r, "valley-ui-io").apply { isDaemon = true } }
    private val main = Handler(Looper.getMainLooper())

    private var model = ModelDownload.Now(ModelDownload.State.READY)
    private var activeTab = TAB_HISTORY
    private var resumed = false

    private lateinit var insightsTab: InsightsTab
    private lateinit var historyTab: HistoryTab
    private lateinit var dictTab: DictionaryTab
    private lateinit var settingsTab: SettingsTab
    private lateinit var tabViews: List<View>
    private lateinit var navIcons: List<UiKit.NavIcon>
    private lateinit var navLabels: List<TextView>

    private val watchModel = object : Runnable {
        override fun run() {
            val now = download.now()
            if (now != model) {
                model = now
                refreshSetupAll()
            }
            if (now.state != ModelDownload.State.READY) {
                main.postDelayed(this, 1000L)
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        store = Store(this)
        UiKit.applyThemeMode(this, store.themeMode)
        super.onCreate(savedInstanceState)
        download = ModelDownload(this)
        activeTab = savedInstanceState?.getInt(STATE_TAB, TAB_HISTORY) ?: TAB_HISTORY

        val root = UiKit.column(this).apply {
            setBackgroundColor(getColor(R.color.canvas))
        }
        val contentHost = FrameLayout(this)

        insightsTab = InsightsTab(this, io, ::restartModel)
        historyTab = HistoryTab(this, store, io, ::restartModel)
        dictTab = DictionaryTab(this, store, io, ::restartModel)
        settingsTab = SettingsTab(this, store, io, ::restartModel)
        tabViews = listOf(insightsTab.root, historyTab.root, dictTab.root, settingsTab.root)
        tabViews.forEach { contentHost.addView(it, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT)) }

        root.addView(contentHost, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        root.addView(buildBottomBar())

        setContentView(root)
        val isNight = (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES
        val lightMask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        window.insetsController?.setSystemBarsAppearance(if (isNight) 0 else lightMask, lightMask)
        root.setOnApplyWindowInsetsListener { v, insets ->
            val b = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.ime() or WindowInsets.Type.displayCutout())
            v.setPadding(b.left, b.top, b.right, b.bottom)
            insets
        }

        selectTab(activeTab, initial = true)

        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 1)
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putInt(STATE_TAB, activeTab)
    }

    override fun onResume() {
        super.onResume()
        resumed = true
        store.onChange(this, true)
        model = download.now()
        refreshSetupAll()
        refreshActiveTab()
        historyTab.setActive(activeTab == TAB_HISTORY, isResumed = true)
        main.removeCallbacks(watchModel)
        main.post(watchModel)
        SyncManager.triggerNow(this)
    }

    override fun onPause() {
        resumed = false
        store.onChange(this, false)
        main.removeCallbacks(watchModel)
        historyTab.setActive(false, isResumed = false)
        super.onPause()
    }

    override fun onDestroy() {
        io.shutdown()
        super.onDestroy()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        if (hasFocus) {
            refreshSetupAll()
        }
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<String>, results: IntArray) {
        refreshSetupAll()
    }

    override fun onSharedPreferenceChanged(prefs: SharedPreferences?, key: String?) {
        when (key) {
            "history_rev" -> {
                historyTab.loadFirstPage()
                if (activeTab == TAB_INSIGHTS) insightsTab.refreshData()
            }
            "words_rev" -> {
                if (activeTab == TAB_DICT) dictTab.refreshData()
            }
            "sync_rev", "sync_enabled", "sync_token", "key" -> {
                settingsTab.refresh(model)
            }
            else -> refreshSetupAll()
        }
    }

    private fun buildBottomBar(): View {
        val wrap = UiKit.column(this).apply {
            setBackgroundColor(getColor(R.color.bar_bg))
        }
        wrap.addView(UiKit.line(this, startDp = 0))
        val bar = UiKit.row(this).apply {
            minimumHeight = px(58)
            setPadding(px(8), px(6), px(8), px(6))
        }
        val titles = listOf("洞察", "历史", "词典", "设置")
        val icons = ArrayList<UiKit.NavIcon>(4)
        val labels = ArrayList<TextView>(4)
        titles.forEachIndexed { idx, title ->
            val icon = UiKit.NavIcon(this, idx)
            val lbl = UiKit.label(this, title, UiKit.FS_META, R.color.muted, bold = true).apply {
                gravity = Gravity.CENTER
                setPadding(0, px(3), 0, 0)
            }
            icons.add(icon)
            labels.add(lbl)
            val item = UiKit.column(this).apply {
                gravity = Gravity.CENTER
                background = UiKit.ripple(this@MainActivity, radiusDp = 12)
                setPadding(px(4), px(4), px(4), px(4))
                addView(icon)
                addView(lbl)
                setOnClickListener { selectTab(idx) }
            }
            bar.addView(item, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        }
        navIcons = icons
        navLabels = labels
        wrap.addView(bar)
        return wrap
    }

    private fun selectTab(idx: Int, initial: Boolean = false) {
        if (!initial && idx == activeTab) return
        activeTab = idx.coerceIn(0, 3)
        tabViews.forEachIndexed { i, v ->
            v.visibility = if (i == activeTab) View.VISIBLE else View.GONE
        }
        navIcons.forEachIndexed { i, ic -> ic.active = i == activeTab }
        navLabels.forEachIndexed { i, tv ->
            tv.setTextColor(getColor(if (i == activeTab) R.color.accent_ink_soft else R.color.muted))
        }
        historyTab.setActive(activeTab == TAB_HISTORY, resumed)
        refreshActiveTab()
    }

    private fun refreshSetupAll() {
        insightsTab.refreshSetup(model)
        historyTab.refreshSetup(model)
        dictTab.refreshSetup(model)
        settingsTab.refresh(model)
    }

    private fun refreshActiveTab() {
        when (activeTab) {
            TAB_INSIGHTS -> insightsTab.refreshData()
            TAB_HISTORY -> historyTab.loadFirstPage()
            TAB_DICT -> dictTab.refreshData()
            TAB_SETTINGS -> settingsTab.refresh(model)
        }
    }

    private fun restartModel(metered: Boolean) {
        model = download.start(metered)
        refreshSetupAll()
        main.removeCallbacks(watchModel)
        main.postDelayed(watchModel, 1000L)
    }

    private companion object {
        const val STATE_TAB = "active_tab"
        const val TAB_INSIGHTS = 0
        const val TAB_HISTORY = 1
        const val TAB_DICT = 2
        const val TAB_SETTINGS = 3
    }
}
