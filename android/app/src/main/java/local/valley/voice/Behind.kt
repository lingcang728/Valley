package local.valley.voice

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityService.ScreenshotResult
import android.accessibilityservice.AccessibilityService.TakeScreenshotCallback
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Rect
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityWindowInfo
import java.util.concurrent.Executors

/** 键盘上方那片页面的几十个平均色。[bright] 0 到 100；[flat] 是键盘背后只剩纯色；[left]、[right] 是贴着键盘两个上角的颜色。 */
class Page(val bright: Int, val flat: Boolean, val left: Int, val right: Int, val cells: IntArray) {
    fun pack() = intArrayOf(bright, if (flat) 1 else 0, left, right) + cells

    companion object {
        const val COLS = 6
        const val ROWS = 5

        fun of(a: IntArray?) = a?.takeIf { it.size == 4 + COLS * ROWS }?.let { Page(it[0], it[1] == 1, it[2], it[3], it.copyOfRange(4, it.size)) }
    }
}

/**
 * 看山谷键盘上方的页面是什么颜色，键盘好决定用浅玻璃还是深玻璃、映出什么颜色。
 * 画面只在内存里算几十个平均色，算完就丢：不存、不传、不进日志。密码框里不看，页面禁止截屏就当不知道。
 */
class Behind(private val service: AccessibilityService, private val tell: (Page?) -> Unit) {
    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "valley-behind").apply { isDaemon = true } }
    private var on = false
    private var shownAt = 0L
    private var lookedAt = 0L
    private val look = Runnable { look() }

    /** 键盘显示期间才听滚动和换页，收起就不听了。 */
    fun watch(shown: Boolean) {
        main.removeCallbacks(look)
        if (on != shown) {
            on = shown
            runCatching {
                service.serviceInfo = service.serviceInfo.apply {
                    val more = AccessibilityEvent.TYPE_VIEW_SCROLLED or AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED
                    eventTypes = if (shown) eventTypes or more else eventTypes and more.inv()
                }
            }
        }
        if (!shown) return
        shownAt = SystemClock.uptimeMillis()
        look()
        // 弹出时页面往往还在挪位置，停稳了再看一次。
        main.postDelayed(look, SHOWN_MS)
    }

    /** 页面动了：停下来马上看；一直在动就隔一会儿看一眼，不等它停。 */
    fun stirred() {
        if (!on) return
        val now = SystemClock.uptimeMillis()
        // 刚弹出那次要等滑到位，别被这里提前。
        val due = maxOf(now + SETTLE_MS, shownAt + SHOWN_MS)
        if (now - lookedAt > EVERY_MS && main.hasCallbacks(look)) return
        main.removeCallbacks(look)
        main.postAtTime(look, due)
    }

    private fun look() {
        if (!on) return
        lookedAt = SystemClock.uptimeMillis()
        val info = service.inputMethod?.currentInputEditorInfo
        if (Build.VERSION.SDK_INT < 34 || info != null && ScreenReader.isSecret(info)) return tell(null)
        val screen = service.resources.displayMetrics.let { Rect(0, 0, it.widthPixels, it.heightPixels) }
        val at = Rect()
        val all = runCatching { service.windows }.getOrNull().orEmpty()
        // 键盘上沿在哪；还没滑到位时先按常见高度估。
        val edge = all.firstOrNull { it.type == AccessibilityWindowInfo.TYPE_INPUT_METHOD }?.let { it.getBoundsInScreen(at); at.top }
            ?.takeIf { it in screen.height() * 3 / 10..screen.height() * 8 / 10 } ?: (screen.height() * 51 / 100)
        val above = Rect(0, edge - screen.height() * 22 / 100, screen.width(), edge - 4)
        val below = Rect(0, edge + 60, screen.width(), screen.height() * 96 / 100)
        val window = all.filter { it.type == AccessibilityWindowInfo.TYPE_APPLICATION }.sortedByDescending { it.layer }
            .firstOrNull { w ->
                w.getBoundsInScreen(at)
                val common = Rect()
                common.setIntersect(at, above) && common.width() * common.height() * 10L >= above.width() * above.height() * 6L
            } ?: return tell(null)
        window.getBoundsInScreen(at)
        above.offset(-at.left, -at.top)
        below.offset(-at.left, -at.top)
        service.takeScreenshotOfWindow(window.id, worker, object : TakeScreenshotCallback {
            override fun onSuccess(result: ScreenshotResult) {
                val v = runCatching { result.hardwareBuffer.use { b -> Bitmap.wrapHardwareBuffer(b, result.colorSpace)?.let { page(it, above, below) } } }.getOrNull()
                main.post { if (on) tell(v) }
            }

            override fun onFailure(code: Int) {
                // 看得太勤被系统拒了：保持现在的样子，过会儿再看。
                if (code == AccessibilityService.ERROR_TAKE_SCREENSHOT_INTERVAL_TIME_SHORT) main.post(::stirred)
                else main.post { if (on) tell(null) }
            }
        })
    }

    private fun page(hard: Bitmap, above: Rect, below: Rect): Page? {
        val soft = hard.copy(Bitmap.Config.ARGB_8888, false) ?: return null
        hard.recycle()
        if (!above.intersect(0, 0, soft.width, soft.height)) return null
        // 第 0 行紧挨着键盘，越往后越靠上：倒影就是这个顺序。
        val cells = IntArray(Page.COLS * Page.ROWS) { n ->
            val x = n % Page.COLS
            val y = Page.ROWS - 1 - n / Page.COLS
            var r = 0
            var g = 0
            var b = 0
            for (i in 0 until 8) for (k in 0 until 8) {
                val c = soft.getPixel(above.left + above.width() * (x * 8 + i) / (Page.COLS * 8), above.top + above.height() * (y * 8 + k) / (Page.ROWS * 8))
                r += Color.red(c)
                g += Color.green(c)
                b += Color.blue(c)
            }
            Color.rgb(r / 64, g / 64, b / 64)
        }
        val left = soft.getPixel(above.left + 2, above.bottom - 2) or (255 shl 24)
        val right = soft.getPixel(above.right - 3, above.bottom - 2) or (255 shl 24)
        // 键盘底下只剩一种颜色，说明页面已经缩短，后面没有画面可透。
        var low = 255
        var high = 0
        if (below.intersect(0, 0, soft.width, soft.height)) for (i in 0 until GRID) for (k in 0 until GRID) {
            val v = bright(soft.getPixel(below.left + below.width() * i / GRID, below.top + below.height() * k / GRID))
            low = minOf(low, v)
            high = maxOf(high, v)
        }
        soft.recycle()
        return Page(cells.sumOf { bright(it) } / cells.size * 100 / 255, high - low < 8, left, right, cells)
    }

    private fun bright(c: Int) = (Color.red(c) * 299 + Color.green(c) * 587 + Color.blue(c) * 114) / 1000

    companion object {
        private const val GRID = 24
        private const val SETTLE_MS = 160L
        private const val SHOWN_MS = 400L
        /** 系统不让截得比 0.33 秒更勤。 */
        private const val EVERY_MS = 400L
    }
}
