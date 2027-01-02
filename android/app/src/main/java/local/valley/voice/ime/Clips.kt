package local.valley.voice.ime

import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.database.ContentObserver
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.os.Handler
import android.os.Looper
import local.valley.voice.Clip
import local.valley.voice.ClipStore
import java.util.concurrent.Executors

/** 剪贴板历史在键盘这头：输入法可以在后台看到复制，所以由它来记；内容存在主进程。 */
class Clips(private val context: Context, private val onNew: (Clip) -> Unit) {
    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "valley-clips").apply { isDaemon = true } }
    private val board = context.getSystemService(ClipboardManager::class.java)

    /** 一次复制系统可能通知好几遍，只记一遍。 */
    private var stamp = 0L

    private val heard = ClipboardManager.OnPrimaryClipChangedListener {
        val d = board.primaryClipDescription ?: return@OnPrimaryClipChangedListener
        if (d.timestamp == stamp || d.label == ClipStore.OURS || d.extras?.getBoolean(ClipDescription.EXTRA_IS_SENSITIVE) == true) return@OnPrimaryClipChangedListener
        stamp = d.timestamp
        val item = board.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0) ?: return@OnPrimaryClipChangedListener
        val uri = item.uri
        val text = item.text?.toString()
        worker.execute {
            when {
                !text.isNullOrBlank() -> ClipStore.ask(context, "text", text)
                uri != null && context.contentResolver.getType(uri)?.startsWith("image/") == true -> ClipStore.ask(context, "image", uri.toString())
            }
        }
    }

    private val watch = object : ContentObserver(main) {
        override fun onChange(self: Boolean) {
            latest()
            changed?.invoke()
        }
    }

    /** 开着的剪贴板面板：历史一变就重画。 */
    var changed: (() -> Unit)? = null

    fun open() {
        board.addPrimaryClipChangedListener(heard)
        context.contentResolver.registerContentObserver(ClipStore.URI, true, watch)
    }

    fun close() {
        board.removePrimaryClipChangedListener(heard)
        context.contentResolver.unregisterContentObserver(watch)
        worker.shutdown()
    }

    private fun run(body: () -> Unit) {
        if (!worker.isShutdown) worker.execute(body)
    }

    /** 看看最新一条，是刚复制的就交给 [onNew]。 */
    fun latest() = run {
        val c = ClipStore.list(ClipStore.ask(context, "latest")).firstOrNull() ?: return@run
        if (System.currentTimeMillis() - c.at < FRESH) main.post { onNew(c) }
    }

    /** 去电脑那边取一趟，取到了会从 [onNew] 回来。 */
    fun pull() = run { ClipStore.ask(context, "pull") }

    /** [done] 的第二个参数：历史是不是关着。 */
    fun list(done: (List<Clip>, Boolean) -> Unit) = run {
        val got = ClipStore.ask(context, "list")
        val all = ClipStore.list(got)
        main.post { done(all, got.optBoolean("off")) }
    }

    /** 列表里只有开头一截，用的时候取全文。 */
    fun full(c: Clip, done: (Clip?) -> Unit) = run {
        val got = ClipStore.ask(context, "get", c.id).optJSONObject("clip")?.let(Clip::of)
        main.post { done(got) }
    }

    fun pin(c: Clip, done: () -> Unit) = change(done) { ClipStore.ask(context, "pin", c.id, android.os.Bundle().apply { putBoolean("on", !c.pinned) }) }
    fun delete(c: Clip, done: () -> Unit) = change(done) { ClipStore.ask(context, "delete", c.id) }
    fun clear(done: () -> Unit) = change(done) { ClipStore.ask(context, "clear") }

    private fun change(done: () -> Unit, body: () -> Unit) = run {
        body()
        main.post(done)
    }

    fun thumb(c: Clip, side: Int, done: (Bitmap) -> Unit) = run {
        val bmp = runCatching {
            ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.contentResolver, ClipStore.uri(c.id))) { d, info, _ ->
                val short = minOf(info.size.width, info.size.height)
                if (short > side) d.setTargetSampleSize((short / side).coerceAtLeast(1))
            }
        }.getOrNull() ?: return@run
        main.post { done(bmp) }
    }

    private companion object {
        /** 这么久之内复制的才在工具栏上提。 */
        const val FRESH = 3 * 60_000L
    }
}
