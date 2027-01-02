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
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.widget.FrameLayout
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import androidx.recyclerview.widget.RecyclerView
import androidx.viewpager2.widget.ViewPager2
import java.util.concurrent.Executors

/**
 * 原生安卓四页主界面：洞察 / 历史 / 词典 / 设置（默认打开「历史」）。
 * - 使用官方 `ViewPager2` 实现多指安全、速度衔接、边缘返回友好的横滑翻页；
 * - 底部采用 API 33+ 原生 `RenderNode + RenderEffect` 悬浮毛玻璃可拖动底栏 `FloatingBlurDock`
 *   （0.25× 裁剪降采样实时模糊 + 单遍绘制零重影 + 拖动触觉与真实动量弹簧）；
 * - 接入 Android 13+ 预测性返回：优先清空搜索 / 收起展开项 / 回到历史页，再自然退回桌面。
 */
class MainActivity : Activity(), SharedPreferences.OnSharedPreferenceChangeListener {
    private lateinit var store: Store
    private lateinit var download: ModelDownload
    private val io = Executors.newSingleThreadExecutor { r -> Thread(r, "valley-ui-io").apply { isDaemon = true } }
    private val main = Handler(Looper.getMainLooper())

    private var model = ModelDownload.Now(ModelDownload.State.READY)
    private var activeTab = TAB_HISTORY
    private var resumed = false
    private var followingSwipe = false
    private var backRegistered = false

    private lateinit var insightsTab: InsightsTab
    private lateinit var historyTab: HistoryTab
    private lateinit var dictTab: DictionaryTab
    private lateinit var settingsTab: SettingsTab
    private lateinit var pager: ViewPager2
    private lateinit var dock: FloatingBlurDock
    private lateinit var bottomScrim: View

    private val backCallback = OnBackInvokedCallback {
        handleInternalBack()
    }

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
        store.clearLegacyCloudPrefs()
        UiKit.applyThemeMode(this, store.themeMode)
        super.onCreate(savedInstanceState)
        window.setDecorFitsSystemWindows(false)
        download = ModelDownload(this)
        activeTab = savedInstanceState?.getInt(STATE_TAB, TAB_HISTORY) ?: TAB_HISTORY

        val root = FrameLayout(this).apply {
            background = AlightGlass.canvasDrawable(this@MainActivity)
        }

        val onScrolled: () -> Unit = {
            if (::dock.isInitialized) dock.invalidateBlur()
        }

        insightsTab = InsightsTab(this, io, onScrolled)
        historyTab = HistoryTab(this, store, io, { selectTab(TAB_SETTINGS) }, ::syncBackRegistration, onScrolled)
        dictTab = DictionaryTab(this, store, io, ::syncBackRegistration, onScrolled)
        settingsTab = SettingsTab(this, store, io, ::restartModel, onScrolled)

        val pages = listOf(insightsTab.root, historyTab.root, dictTab.root, settingsTab.root)
        pager = ViewPager2(this).apply {
            orientation = ViewPager2.ORIENTATION_HORIZONTAL
            offscreenPageLimit = 3
            (getChildAt(0) as? RecyclerView)?.overScrollMode = View.OVER_SCROLL_NEVER
            adapter = TabPagerAdapter(pages)
            registerOnPageChangeCallback(object : ViewPager2.OnPageChangeCallback() {
                override fun onPageScrollStateChanged(state: Int) {
                    when (state) {
                        ViewPager2.SCROLL_STATE_DRAGGING -> followingSwipe = true
                        ViewPager2.SCROLL_STATE_IDLE -> if (followingSwipe) {
                            followingSwipe = false
                            dock.setPageProgress(currentItem.toFloat())
                        }
                    }
                }

                override fun onPageScrolled(position: Int, positionOffset: Float, positionOffsetPixels: Int) {
                    if (::dock.isInitialized) {
                        if (followingSwipe) dock.setPageProgress(position + positionOffset)
                        else dock.invalidateBlur()
                    }
                }

                override fun onPageSelected(position: Int) {
                    selectTab(position, fromPager = true)
                    if (::dock.isInitialized) dock.invalidateBlur()
                }
            })
        }

        bottomScrim = View(this).apply {
            background = AlightGlass.bottomScrimDrawable(this@MainActivity)
            isClickable = false
            isFocusable = false
        }

        dock = FloatingBlurDock(this, listOf("洞察", "历史", "词典", "设置"), pager, activeTab) { idx ->
            selectTab(idx)
        }

        root.addView(pager, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        root.addView(bottomScrim, FrameLayout.LayoutParams(MATCH_PARENT, px(88), Gravity.BOTTOM))
        root.addView(
            dock,
            FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL).apply {
                marginStart = px(20)
                marginEnd = px(20)
                bottomMargin = px(12)
            },
        )

        setContentView(root)
        val isNight = (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES
        val lightMask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        window.insetsController?.setSystemBarsAppearance(if (isNight) 0 else lightMask, lightMask)

        root.setOnApplyWindowInsetsListener { _, insets ->
            val sys = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
            val ime = insets.getInsets(WindowInsets.Type.ime())
            val keyboardOpen = ime.bottom > sys.bottom + px(80)
            pager.setPadding(sys.left, sys.top, sys.right, if (keyboardOpen) ime.bottom else 0)
            val dockVis = if (keyboardOpen) View.GONE else View.VISIBLE
            dock.visibility = dockVis
            bottomScrim.visibility = dockVis
            (dock.layoutParams as FrameLayout.LayoutParams).apply {
                marginStart = px(20) + sys.left
                marginEnd = px(20) + sys.right
                bottomMargin = sys.bottom + px(10)
            }
            dock.requestLayout()
            (bottomScrim.layoutParams as FrameLayout.LayoutParams).height = sys.bottom + px(88)
            bottomScrim.requestLayout()
            insightsTab.setBottomInset(sys.bottom)
            historyTab.setBottomInset(sys.bottom)
            dictTab.setBottomInset(sys.bottom)
            settingsTab.setBottomInset(sys.bottom)
            dock.invalidateBlur()
            insets
        }

        selectTab(activeTab, initial = true)

        val perms = buildList {
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                add(Manifest.permission.RECORD_AUDIO)
            }
            if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                add(Manifest.permission.POST_NOTIFICATIONS)
            }
            // 截图自动到电脑、电脑看手机照片都要它；没配对就先不问。
            if (store.paired && (store.shots || store.photos) && !Photos.granted(this@MainActivity)) add(Photos.PERMISSION)
        }
        if (perms.isNotEmpty()) {
            requestPermissions(perms.toTypedArray(), 1)
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putInt(STATE_TAB, activeTab)
    }

    override fun onResume() {
        super.onResume()
        ShareActivity.offer(this)
        resumed = true
        settingsTab.setActive(activeTab == TAB_SETTINGS)
        store.onChange(this, true)
        model = download.now()
        refreshSetupAll()
        settingsTab.refreshPhone()
        if (activeTab != TAB_SETTINGS) refreshActiveTab()
        historyTab.setActive(activeTab == TAB_HISTORY, isResumed = true)
        syncBackRegistration()
        main.removeCallbacks(watchModel)
        main.post(watchModel)
        // 无障碍服务若在冷启瞬间正在绑定，600ms 后再复查一次，避免闪现假掉线。
        main.postDelayed({ if (resumed) refreshSetupAll() }, 600L)
        if (store.paired) {
            SyncManager.startWatching(applicationContext)
            SyncManager.triggerNow(this)
        }

    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: android.content.Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == PairScanner.PICK && resultCode == RESULT_OK) {
            data?.data?.let { settingsTab.scanner.readImage(it) }
        }
    }

    override fun onPause() {
        settingsTab.scanner.stop()
        resumed = false
        settingsTab.setActive(false)
        store.onChange(this, false)
        main.removeCallbacks(watchModel)
        historyTab.setActive(false, isResumed = false)
        super.onPause()
    }

    override fun onDestroy() {
        if (backRegistered) {
            runCatching { onBackInvokedDispatcher.unregisterOnBackInvokedCallback(backCallback) }
            backRegistered = false
        }
        historyTab.dispose()
        io.shutdown()
        super.onDestroy()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        if (hasFocus) {
            refreshSetupAll()
        }
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<String>, results: IntArray) {
        if (code == PairScanner.CAMERA) {
            if (results.firstOrNull() == PackageManager.PERMISSION_GRANTED) settingsTab.scanner.openCamera()
            else BottomSheet.showHelp(this, "没有相机权限", "可以通过「从图片识别」完成配对。")
            return
        }
        refreshSetupAll()
        PhoneLink.sync(this)
        settingsTab.refreshPhone()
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
            "sync_rev", "lan_peer", "lan_last" -> if (activeTab == TAB_SETTINGS) settingsTab.refreshSyncState()
            "service_rev" -> refreshSetupAll()
            "key" -> settingsTab.refresh(model)
        }
    }

    private fun canHandleBackInternally(): Boolean = when (activeTab) {
        TAB_HISTORY -> historyTab.canHandleBack()
        TAB_DICT -> dictTab.canHandleBack() || activeTab != TAB_HISTORY
        else -> activeTab != TAB_HISTORY
    }

    private fun syncBackRegistration() {
        val want = canHandleBackInternally()
        if (want && !backRegistered) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                backCallback,
            )
            backRegistered = true
        } else if (!want && backRegistered) {
            onBackInvokedDispatcher.unregisterOnBackInvokedCallback(backCallback)
            backRegistered = false
        }
    }

    private fun handleInternalBack() {
        when (activeTab) {
            TAB_HISTORY -> if (historyTab.consumeBack()) {
                syncBackRegistration()
                return
            }
            TAB_DICT -> if (dictTab.consumeBack()) {
                syncBackRegistration()
                return
            }
        }
        if (activeTab != TAB_HISTORY) {
            selectTab(TAB_HISTORY)
        }
    }

    private fun selectTab(idx: Int, initial: Boolean = false, fromPager: Boolean = false) {
        val clamped = idx.coerceIn(0, 3)
        if (!initial && clamped == activeTab) return
        activeTab = clamped
        // 手指横滑时只跟随实际页偏移。点按或拖底栏时由滑块自己落位，忽略翻页动画的中间帧。
        if (!fromPager) {
            followingSwipe = false
            if (pager.currentItem != activeTab) {
                val adjacent = kotlin.math.abs(pager.currentItem - activeTab) == 1
                pager.setCurrentItem(activeTab, !initial && adjacent && pager.scrollState == ViewPager2.SCROLL_STATE_IDLE)
            }
        }
        dock.setSelectedIndex(activeTab, followSwipe = followingSwipe)
        dock.invalidateBlur()
        settingsTab.setActive(activeTab == TAB_SETTINGS && resumed)
        historyTab.setActive(activeTab == TAB_HISTORY, resumed)
        if (resumed) refreshActiveTab()
        syncBackRegistration()
    }

    private fun refreshSetupAll() {
        historyTab.refreshSetup(model)
        if (activeTab == TAB_SETTINGS) settingsTab.refresh(model)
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
        // 切换档位时当前档位已下载：释放旧模型并刷新，不重复下载；未下载才走系统下载服务。
        if (Core.model(this) != null) {
            Core.releaseNow {
                runOnUiThread {
                    if (isDestroyed) return@runOnUiThread
                    model = download.now()
                    refreshSetupAll()
                    settingsTab.refreshRuntimeSoon()
                }
            }
            return
        }
        model = download.start(metered)
        refreshSetupAll()
        main.removeCallbacks(watchModel)
        main.postDelayed(watchModel, 1000L)
    }

    private class TabPagerAdapter(private val pages: List<View>) :
        RecyclerView.Adapter<TabPagerAdapter.PageHolder>() {
        class PageHolder(val container: FrameLayout) : RecyclerView.ViewHolder(container)

        override fun getItemCount(): Int = pages.size

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): PageHolder {
            val box = FrameLayout(parent.context).apply {
                layoutParams = ViewGroup.LayoutParams(MATCH_PARENT, MATCH_PARENT)
            }
            return PageHolder(box)
        }

        override fun onBindViewHolder(holder: PageHolder, position: Int) {
            val page = pages[position]
            (page.parent as? ViewGroup)?.removeView(page)
            holder.container.removeAllViews()
            holder.container.addView(page, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        }
    }

    private companion object {
        const val STATE_TAB = "active_tab"
        const val TAB_INSIGHTS = 0
        const val TAB_HISTORY = 1
        const val TAB_DICT = 2
        const val TAB_SETTINGS = 3
    }
}
