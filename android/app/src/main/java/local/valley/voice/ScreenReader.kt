package local.valley.voice

import android.accessibilityservice.AccessibilityService
import android.graphics.Rect
import android.os.SystemClock
import android.text.InputType
import android.view.WindowManager
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityWindowInfo
import android.view.inputmethod.EditorInfo
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

/**
 * 手机读屏（后台单线程）：
 * - 录音开始立即读一遍当前应用窗口里看得见的文字，以及无障碍输入通道里的光标前后各 1000 字；
 * - 跳过密码框、密码节点、输入法键盘和山谷自己的悬浮窗；
 * - 录音期间每 3 秒再读一遍，交给 Rust 的 `valley_text::screen::merge` 合并；
 * - 停止录音时若第一遍还没读完，最多等 0.4 秒。
 * - 原文只在内存里传给 Rust，不写盘、不进日志。读屏失败绝不影响录音和出字。
 */
class ScreenReader(private val service: AccessibilityService) {
    class Snapshot(
        val pkg: String,
        val title: String,
        val before: String,
        val after: String,
        val visible: String,
        val ms: Int,
        val nodes: Int,
        val rootInfo: String,
    )

    private class Session {
        @Volatile var stopped = false
        @Volatile var reads = 0
        val stopLatch = CountDownLatch(1)
        val firstDone = CountDownLatch(1)

        fun stop() {
            stopped = true
            stopLatch.countDown()
        }
    }

    private val worker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "valley-screen").apply { isDaemon = true }
    }
    @Volatile private var current: Session? = null

    fun start(canRead: () -> Boolean) {
        current?.stop()
        val session = Session()
        current = session
        worker.execute {
            val started = SystemClock.elapsedRealtime()
            try {
                if (!canRead()) return@execute
                while (!session.stopped && SystemClock.elapsedRealtime() - started < MAX_DURATION_MS) {
                    val snap = runCatching { readOnce() }.getOrNull()
                    if (snap != null && current === session && (!session.stopped || session.reads == 0)) {
                        runCatching {
                            Core.pushScreen(snap.title, snap.before, snap.after, snap.visible, snap.ms)
                        }
                        session.reads++
                    }
                    session.firstDone.countDown()
                    if (session.stopped) break
                    session.stopLatch.await(REREAD_INTERVAL_MS, TimeUnit.MILLISECONDS)
                }
            } catch (_: Throwable) {
                // 读屏失败不能影响录音和出字。
            } finally {
                session.firstDone.countDown()
            }
        }
    }

    /** 停下并等第一遍读屏（如果还没读完），最多等 waitMs 毫秒。 */
    fun stopAndAwait(waitMs: Long = STOP_WAIT_MS) {
        val session = current ?: return
        session.stop()
        if (session.reads == 0 && waitMs > 0) {
            runCatching { session.firstDone.await(waitMs, TimeUnit.MILLISECONDS) }
        }
        if (current === session) current = null
    }

    fun cancel() {
        val session = current ?: return
        current = null
        session.stop()
    }

    fun readOnce(): Snapshot? {
        val t0 = SystemClock.elapsedRealtime()
        val deadlineNs = System.nanoTime() + READ_BUDGET_NS
        val input = service.inputMethod
        val info = runCatching { input?.currentInputEditorInfo }.getOrNull()
        // 密码框一律不读。
        if (info != null && isSecret(info)) return null

        var before = ""
        var after = ""
        val conn = runCatching { input?.currentInputConnection }.getOrNull()
        if (conn != null) {
            val st = runCatching { conn.getSurroundingText(CURSOR_CHARS, CURSOR_CHARS, 0) }.getOrNull()
            if (st != null) {
                val raw = st.text?.toString().orEmpty()
                val s = st.selectionStart
                val e = st.selectionEnd
                if (s < 0 || e < 0) {
                    before = raw.takeLast(CURSOR_CHARS)
                } else {
                    val lo = minOf(s, e).coerceIn(0, raw.length)
                    val hi = maxOf(s, e).coerceIn(0, raw.length)
                    before = raw.substring(0, lo).takeLast(CURSOR_CHARS)
                    after = raw.substring(hi).take(CURSOR_CHARS)
                }
            }
        }

        val ownPkg = service.packageName
        var targetWindow: AccessibilityWindowInfo? = null
        var root: AccessibilityNodeInfo? = runCatching { service.rootInActiveWindow }.getOrNull()
        if (root != null) {
            val w = runCatching { root.window }.getOrNull()
            val pkg = root.packageName?.toString()
            if (pkg == ownPkg ||
                w?.type == AccessibilityWindowInfo.TYPE_INPUT_METHOD ||
                w?.type == AccessibilityWindowInfo.TYPE_ACCESSIBILITY_OVERLAY
            ) {
                root = null
            } else {
                targetWindow = w
            }
        }
        if (root == null) {
            val wins = runCatching { service.windows }.getOrNull().orEmpty()
            val candidates = wins
                .filter { it.type == AccessibilityWindowInfo.TYPE_APPLICATION }
                .sortedWith(
                    compareByDescending<AccessibilityWindowInfo> { it.isFocused }
                        .thenByDescending { it.isActive }
                        .thenByDescending { it.layer }
                )
            for (w in candidates) {
                val r = runCatching { w.root }.getOrNull() ?: continue
                if (r.packageName?.toString() != ownPkg) {
                    targetWindow = w
                    root = r
                    break
                }
            }
        }

        val pkg = root?.packageName?.toString() ?: info?.packageName.orEmpty()
        val winTitle = targetWindow?.title?.toString()?.trim().orEmpty()
        val appLabel = if (pkg.isNotEmpty()) {
            runCatching {
                val pm = service.packageManager
                pm.getApplicationLabel(pm.getApplicationInfo(pkg, 0)).toString()
            }.getOrDefault("")
        } else {
            ""
        }
        val title = when {
            winTitle.isNotEmpty() && appLabel.isNotEmpty() && !winTitle.contains(appLabel) -> "$appLabel - $winTitle"
            winTitle.isNotEmpty() -> winTitle
            else -> appLabel
        }

        val screenBounds = runCatching {
            service.getSystemService(WindowManager::class.java).maximumWindowMetrics.bounds
        }.getOrNull()
        val rect = Rect()
        val rootInfo = if (root != null) {
            "cls=${root.className} vis=${root.isVisibleToUser} kids=${root.childCount}"
        } else {
            "root=null"
        }

        val sb = StringBuilder()
        var lastLine = ""
        var visited = 0
        if (root != null) {
            val stack = ArrayDeque<Pair<AccessibilityNodeInfo, Int>>()
            stack.addLast(root to 0)
            while (stack.isNotEmpty() && sb.length < MAX_CHARS && visited < MAX_NODES) {
                if (System.nanoTime() >= deadlineNs) break
                val (node, depth) = stack.removeLast()
                visited++
                if (node.isPassword) continue
                if (node.packageName?.toString() == ownPkg) continue

                val visible = node.isVisibleToUser
                val onScreen = if (screenBounds != null) {
                    node.getBoundsInScreen(rect)
                    !rect.isEmpty && Rect.intersects(screenBounds, rect)
                } else {
                    true
                }
                // 部分应用（如微信自定义容器）根节点或外层容器会报 isVisibleToUser=false 但子节点在屏内可见；
                // 深层且完全不在屏内的子树才跳过，避免把离屏缓存列表全扫一遍。
                if (!visible && !onScreen && depth > 2) continue

                if (visible || onScreen) {
                    val text = node.text?.toString()?.trim().orEmpty()
                    val desc = node.contentDescription?.toString()?.trim().orEmpty()
                    if (text.isNotEmpty() && text != lastLine) {
                        if (sb.isNotEmpty()) sb.append('\n')
                        sb.append(text.take(MAX_CHARS - sb.length))
                        lastLine = text
                    }
                    if (desc.isNotEmpty() && desc != text && !text.contains(desc) && desc != lastLine && sb.length < MAX_CHARS) {
                        if (sb.isNotEmpty()) sb.append('\n')
                        sb.append(desc.take(MAX_CHARS - sb.length))
                        lastLine = desc
                    }
                }
                if (sb.length >= MAX_CHARS) break

                val count = node.childCount
                for (i in count - 1 downTo 0) {
                    val child = runCatching { node.getChild(i) }.getOrNull() ?: continue
                    stack.addLast(child to depth + 1)
                }
            }
        }

        val elapsed = (SystemClock.elapsedRealtime() - t0).toInt().coerceAtLeast(0)
        return Snapshot(pkg, title, before, after, sb.toString(), elapsed, visited, rootInfo)
    }

    companion object {
        const val CURSOR_CHARS = 1000
        const val MAX_CHARS = 10_000
        const val MAX_NODES = 4_000
        const val READ_BUDGET_NS = 2_500_000_000L
        const val REREAD_INTERVAL_MS = 3_000L
        const val STOP_WAIT_MS = 400L
        const val MAX_DURATION_MS = 10 * 60_000L

        fun isSecret(info: EditorInfo): Boolean {
            val kind = info.inputType and InputType.TYPE_MASK_CLASS
            val variation = info.inputType and InputType.TYPE_MASK_VARIATION
            return when (kind) {
                InputType.TYPE_CLASS_TEXT -> variation == InputType.TYPE_TEXT_VARIATION_PASSWORD ||
                    variation == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD ||
                    variation == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
                InputType.TYPE_CLASS_NUMBER -> variation == InputType.TYPE_NUMBER_VARIATION_PASSWORD
                else -> false
            }
        }
    }
}
