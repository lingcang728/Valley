package local.valley.voice

import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Log
import android.webkit.MimeTypeMap
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID
import java.util.concurrent.Executors

/**
 * 发件箱：从相册等处分享过来的文件先抄一份，再直连交给电脑；不在家就留着，回到家里 Wi-Fi 自动补发。
 * 做法参考 LocalSend：先送清单，电脑说缺哪几个就只送哪几个，所以断在一半下次接着送。
 */
object Outbox {
    private val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "valley-outbox").apply { isDaemon = true } }
    private const val KEEP_MS = 7L * 24 * 3600 * 1000
    private const val FRESH_MS = 10L * 60 * 1000
    const val MOST = 200

    private fun root(ctx: Context) = File(ctx.filesDir, "outbox").apply { mkdirs() }

    /** 抄进发件箱，返回抄了几个。要在分享过来的页面还开着时做，过后就没有读的权限了。 */
    fun add(ctx: Context, uris: List<Uri>): Int {
        val id = UUID.randomUUID().toString().replace("-", "")
        val dir = File(root(ctx), id).apply { mkdirs() }
        val files = JSONArray()
        for (u in uris.take(MOST)) {
            val f = File(dir, files.length().toString())
            val one = runCatching { copy(ctx, u, f) }.getOrNull()
            if (one == null) f.delete() else files.put(one)
        }
        if (files.length() == 0) {
            dir.deleteRecursively()
            return 0
        }
        // 清单最后写：有清单才算一批完整的。
        val tmp = File(dir, "list.tmp")
        tmp.writeText(JSONObject().put("id", id).put("at", System.currentTimeMillis()).put("files", files).toString())
        tmp.renameTo(File(dir, "list.json"))
        return files.length()
    }

    /** 抄一份到 [to]。HEIC 电脑上很多软件打不开，转成 JPEG。 */
    fun copy(ctx: Context, uri: Uri, to: File): JSONObject {
        val cr = ctx.contentResolver
        var mime = cr.getType(uri).orEmpty()
        var name = runCatching {
            cr.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
        }.getOrNull() ?: uri.lastPathSegment?.substringAfterLast('/') ?: "file"
        if (mime == "image/heic" || mime == "image/heif") {
            val bmp = ImageDecoder.decodeBitmap(ImageDecoder.createSource(cr, uri)) { d, _, _ -> d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE }
            to.outputStream().use { bmp.compress(Bitmap.CompressFormat.JPEG, 95, it) }
            bmp.recycle()
            mime = "image/jpeg"
            name = name.substringBeforeLast('.') + ".jpg"
        } else {
            (cr.openInputStream(uri) ?: error("打不开")).use { i -> to.outputStream().use { i.copyTo(it, 256 * 1024) } }
            if ('.' !in name) MimeTypeMap.getSingleton().getExtensionFromMimeType(mime)?.let { name = "$name.$it" }
        }
        if (to.length() == 0L) error("空文件")
        return JSONObject().put("name", name).put("mime", mime).put("bytes", to.length())
    }

    /** [done]：这趟是不是全送到了。 */
    fun soon(context: Context, done: ((Boolean) -> Unit)? = null) {
        val app = context.applicationContext
        worker.execute {
            val all = runCatching { flush(app) }.onFailure { Log.i("Valley", "OUTBOX ${it.javaClass.simpleName}") }.getOrDefault(false)
            done?.invoke(all)
        }
    }

    private fun flush(ctx: Context): Boolean {
        val batches = root(ctx).listFiles().orEmpty().mapNotNull { d ->
            val list = runCatching { JSONObject(File(d, "list.json").readText()) }.getOrNull()
            val age = System.currentTimeMillis() - (list?.optLong("at") ?: d.lastModified())
            if (age > KEEP_MS) d.deleteRecursively()
            if (list == null || age > KEEP_MS) null else d to list
        }.sortedBy { it.second.getLong("at") }
        for ((dir, list) in batches) {
            var ok = false
            Direct.open(ctx, "send") { io ->
                io.wait(30_000)
                io.send(list.put("fresh", System.currentTimeMillis() - list.getLong("at") < FRESH_MS))
                io.flush()
                val need = io.read().getJSONArray("need")
                for (i in 0 until need.length()) File(dir, need.getInt(i).toString()).inputStream().use { it.copyTo(io.output, 256 * 1024) }
                io.flush()
                ok = io.read().optBoolean("ok")
            }
            if (!ok) return false
            Log.i("Valley", "OUTBOX sent=${list.getJSONArray("files").length()}")
            dir.deleteRecursively()
        }
        return true
    }
}
