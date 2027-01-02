package local.valley.voice

import android.content.Context
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * 和电脑互通剪贴板：手机一复制就送过去；键盘弹出、回到家里 Wi-Fi 时把电脑复制的取回来。
 * 走配对时那条固定证书的直连，连不上就算了，下次再说，不重试也不耗电。
 */
object ClipSync {
    private val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "valley-clips").apply { isDaemon = true } }
    private val queued = AtomicBoolean()

    fun soon(context: Context) {
        val app = context.applicationContext
        if (!queued.compareAndSet(false, true)) return
        worker.execute {
            queued.set(false)
            runCatching { run(app) }.onFailure { Log.i("Valley", "CLIP ${it.javaClass.simpleName}") }
        }
    }

    private fun run(ctx: Context) {
        val store = Store(ctx)
        if (store.clipHistory && store.clipSync) Direct.open(ctx, "clip") { exchange(ctx, it) }
    }

    private fun exchange(ctx: Context, io: Direct) {
        val theirs = io.read()
        if (!theirs.optBoolean("on")) return
        val offer = ClipStore.op(ctx, "offer", theirs)
        if (offer.has("error")) return
        io.send(offer)
        for (c in images(offer)) ClipStore.file(ctx, c.getString("id")).inputStream().use { it.copyTo(io.output) }
        io.flush()
        // 什么都不缺也要等对方收完，不然它可能还没写进去连接就断了。
        val got = io.read()
        for (c in images(got)) {
            val id = c.getString("id")
            val bytes = c.getLong("bytes")
            // 编号要拼进文件名，先看一眼样子。
            if (!id.matches(Regex("[a-f0-9]{32}")) || bytes !in 1..IMAGE_MAX) throw IOException("内容不对")
            File(ClipStore.file(ctx, id).path + ".part").outputStream().use { f ->
                var left = bytes
                val buf = ByteArray(64 * 1024)
                while (left > 0) {
                    val n = io.input.read(buf, 0, minOf(left, buf.size.toLong()).toInt())
                    if (n < 0) throw IOException("没传完")
                    f.write(buf, 0, n)
                    left -= n
                }
            }
        }
        val fresh = ClipStore.op(ctx, "finish", got).optJSONObject("fresh")
        val n = got.optJSONArray("rows")?.length() ?: 0
        Log.i("Valley", "CLIP sent=${offer.optJSONArray("rows")?.length()} got=$n")
        if (n == 0) return
        // 电脑上刚复制的直接放进系统剪贴板，长按就能粘贴；旧的只进历史。
        if (fresh != null) runCatching { ClipStore.place(ctx, Clip.of(fresh)) }
        ClipStore.told(ctx)
    }

    private fun images(o: JSONObject) = (o.optJSONArray("rows") ?: JSONArray()).let { a -> (0 until a.length()).map(a::getJSONObject) }
        .filter { it.optString("kind") == "image" && !it.optBoolean("gone") }

    private const val IMAGE_MAX = 16L * 1024 * 1024
}
