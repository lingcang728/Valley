package local.valley.voice

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.graphics.Bitmap
import android.net.Uri
import android.os.Bundle
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.MediaStore
import android.util.Log
import android.util.Size
import android.webkit.MimeTypeMap
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.util.concurrent.Executors
import kotlin.concurrent.thread

/**
 * 在家时和电脑保持的一条直连，由电脑发话、手机应答：看照片、收电脑发来的文件、提醒来取剪贴板。
 * 平时只有隔几分钟一次的心跳；断了等亮屏、连上 Wi-Fi 再连，隔得越久试得越稀。
 */
object PhoneLink {
    private val lock = Object()
    private var want = false
    private var kicked = false
    private var running = false
    private var io: Direct? = null
    private var heard = 0L

    val linked: Boolean get() = synchronized(lock) { io != null }

    fun sync(context: Context) {
        val app = context.applicationContext
        val on = Store(app).paired
        synchronized(lock) {
            want = on
            kicked = true
            if (!on) io?.close()
            if (on && !running) {
                running = true
                thread(name = "valley-link", isDaemon = true) { loop(app) }
            }
            lock.notifyAll()
        }
        Shots.sync(app)
    }

    /** 亮屏、连上 Wi-Fi：断着就马上再连，太久没听到电脑的动静就换一条。 */
    fun kick() = synchronized(lock) {
        if (io != null && SystemClock.elapsedRealtime() - heard > QUIET_MS) io?.close()
        kicked = true
        lock.notifyAll()
    }

    private fun loop(app: Context) {
        var misses = 0
        while (true) {
            synchronized(lock) {
                if (!want) {
                    running = false
                    return
                }
                kicked = false
            }
            val met = runCatching { Direct.open(app, "link") { serve(app, it) } }
                .onFailure { Log.i("Valley", "LINK ${it.javaClass.simpleName}") }.isSuccess
            val was = synchronized(lock) { (io != null).also { io = null } }
            misses = if (was) 0 else misses + 1
            val rest = when {
                met && was -> 2_000L
                misses < 3 -> 10_000L
                misses < 8 -> 120_000L
                else -> 1_800_000L
            }
            synchronized(lock) { if (!kicked && want) lock.wait(rest) }
        }
    }

    private fun serve(app: Context, d: Direct) {
        synchronized(lock) { io = d; heard = SystemClock.elapsedRealtime() }
        d.wait(SILENT_MS)
        Outbox.soon(app)
        while (true) {
            val ask = d.read()
            synchronized(lock) { heard = SystemClock.elapsedRealtime() }
            answer(app, d, ask)
            d.flush()
        }
    }

    private fun answer(app: Context, d: Direct, ask: JSONObject) {
        fun bytes(head: JSONObject, body: ByteArray) {
            d.send(head.put("bytes", body.size))
            d.output.write(body)
        }
        fun fail(why: String) = d.send(JSONObject().put("error", why))
        when (ask.optString("do")) {
            "clip" -> {
                ClipSync.soon(app)
                d.send(JSONObject())
            }
            "list" -> d.send(if (Photos.allowed(app)) Photos.list(app, ask.optBoolean("shots"), ask.optInt("offset"), ask.optInt("limit", 60).coerceIn(1, 120)) else JSONObject().put("error", "off"))
            "thumb" -> {
                val jpg = if (Photos.allowed(app)) runCatching { Photos.thumb(app, ask.getLong("id")) }.getOrNull() else null
                if (jpg == null) fail("这张图打不开") else bytes(JSONObject(), jpg)
            }
            "full" -> {
                val f = File.createTempFile("photo", null, app.cacheDir)
                try {
                    val head = if (Photos.allowed(app)) runCatching { Outbox.copy(app, Photos.uri(ask.getLong("id")), f) }.getOrNull() else null
                    if (head == null) fail("这张图打不开") else {
                        d.send(head)
                        f.inputStream().use { it.copyTo(d.output, 256 * 1024) }
                    }
                } finally {
                    f.delete()
                }
            }
            "take" -> take(app, d, ask.getJSONArray("files"))
            else -> d.send(JSONObject())
        }
    }

    /** 电脑发来的文件：图片、视频进相册的 Valley，其余进「下载/Valley」。都用系统相册接口写，不用另要权限。 */
    private fun take(app: Context, d: Direct, files: JSONArray) {
        d.wait(30_000)
        var n = 0
        for (i in 0 until files.length()) {
            val f = files.getJSONObject(i)
            val name = f.getString("name").substringAfterLast('/').substringAfterLast('\\').take(120).ifBlank { "file" }
            var left = f.getLong("bytes")
            val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()).orEmpty()
            val (table, folder) = when {
                mime.startsWith("image/") -> MediaStore.Images.Media.EXTERNAL_CONTENT_URI to Environment.DIRECTORY_PICTURES
                mime.startsWith("video/") -> MediaStore.Video.Media.EXTERNAL_CONTENT_URI to Environment.DIRECTORY_MOVIES
                else -> MediaStore.Downloads.EXTERNAL_CONTENT_URI to Environment.DIRECTORY_DOWNLOADS
            }
            val cr = app.contentResolver
            val row = cr.insert(table, ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, name)
                if (mime.isNotEmpty()) put(MediaStore.MediaColumns.MIME_TYPE, mime)
                put(MediaStore.MediaColumns.RELATIVE_PATH, "$folder/Valley")
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }) ?: throw IOException("存不下")
            try {
                (cr.openOutputStream(row) ?: throw IOException("存不下")).use { o ->
                    val buf = ByteArray(256 * 1024)
                    while (left > 0) {
                        val got = d.input.read(buf, 0, minOf(left, buf.size.toLong()).toInt())
                        if (got < 0) throw IOException("没传完")
                        o.write(buf, 0, got)
                        left -= got
                    }
                }
                cr.update(row, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
                n++
            } catch (e: Exception) {
                runCatching { cr.delete(row, null, null) }
                throw e
            }
        }
        d.wait(SILENT_MS)
        d.send(JSONObject().put("ok", true))
        runCatching { told(app, files, n) }
    }

    private fun told(app: Context, files: JSONArray, n: Int) {
        val nm = app.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(FILES, "电脑发来的文件", NotificationManager.IMPORTANCE_DEFAULT))
        val first = files.getJSONObject(0).getString("name")
        nm.notify(
            FILES.hashCode(),
            Notification.Builder(app, FILES)
                .setSmallIcon(R.drawable.ic_clipboard)
                .setContentTitle(if (n == 1) "电脑发来一个文件" else "电脑发来 $n 个文件")
                .setContentText("$first · 在相册或「下载」的 Valley 里")
                .setContentIntent(PendingIntent.getActivity(app, 0, Intent(android.app.DownloadManager.ACTION_VIEW_DOWNLOADS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_IMMUTABLE))
                .setAutoCancel(true)
                .build(),
        )
    }

    private const val FILES = "valley_files"
    /** 电脑每 2 分钟发一次心跳，超过这么久没动静就当断了。 */
    private const val SILENT_MS = 300_000
    private const val QUIET_MS = 150_000L
}

/** 手机相册，只在电脑来问时才读。 */
object Photos {
    private val TABLE: Uri = MediaStore.Images.Media.EXTERNAL_CONTENT_URI
    const val PERMISSION = Manifest.permission.READ_MEDIA_IMAGES
    private const val SHOTS = "(relative_path LIKE '%screenshot%' OR relative_path LIKE '%截屏%' OR relative_path LIKE '%截图%')"

    fun granted(ctx: Context) = ctx.checkSelfPermission(PERMISSION) == PackageManager.PERMISSION_GRANTED
    fun allowed(ctx: Context) = Store(ctx).photos && granted(ctx)
    fun uri(id: Long): Uri = ContentUris.withAppendedId(TABLE, id)

    fun list(ctx: Context, shots: Boolean, offset: Int, limit: Int): JSONObject {
        val out = JSONArray()
        query(ctx, if (shots) SHOTS else null, limit, offset) { id, name, at, w, h, size ->
            out.put(JSONObject().put("id", id).put("name", name).put("at", at).put("w", w).put("h", h).put("bytes", size))
        }
        return JSONObject().put("items", out)
    }

    /** 最近半分钟里最新的一张截图。 */
    fun shot(ctx: Context): Long? {
        var found: Long? = null
        query(ctx, "$SHOTS AND date_added >= ${System.currentTimeMillis() / 1000 - 30}", 1, 0) { id, _, _, _, _, _ -> found = id }
        return found
    }

    private fun query(ctx: Context, where: String?, limit: Int, offset: Int, each: (Long, String, Long, Int, Int, Long) -> Unit) {
        val args = Bundle().apply {
            where?.let { putString(ContentResolver.QUERY_ARG_SQL_SELECTION, it) }
            putString(ContentResolver.QUERY_ARG_SQL_SORT_ORDER, "date_added DESC, _id DESC")
            putInt(ContentResolver.QUERY_ARG_LIMIT, limit)
            putInt(ContentResolver.QUERY_ARG_OFFSET, offset)
        }
        ctx.contentResolver.query(TABLE, arrayOf("_id", "_display_name", "date_added", "width", "height", "_size"), args, null)?.use { c ->
            while (c.moveToNext()) each(c.getLong(0), c.getString(1).orEmpty(), c.getLong(2) * 1000, c.getInt(3), c.getInt(4), c.getLong(5))
        }
    }

    fun thumb(ctx: Context, id: Long): ByteArray {
        val bmp = ctx.contentResolver.loadThumbnail(uri(id), Size(384, 384), null)
        return ByteArrayOutputStream().also { bmp.compress(Bitmap.CompressFormat.JPEG, 82, it) }.toByteArray()
    }
}

/** 截完图自动记进剪贴板历史，跟着就到电脑的剪贴板里。 */
object Shots {
    private val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "valley-shots").apply { isDaemon = true } }
    private var watch: ContentObserver? = null
    private var last = 0L

    @Synchronized
    fun sync(app: Context) {
        val s = Store(app)
        val on = s.paired && s.shots && s.clipHistory && s.clipSync && Photos.granted(app)
        val cr = app.contentResolver
        if (on == (watch != null)) return
        watch?.let(cr::unregisterContentObserver)
        watch = null
        if (!on) return
        // 开之前就有的那张不补发。
        worker.execute { last = runCatching { Photos.shot(app) }.getOrNull() ?: 0L }
        watch = object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(self: Boolean) {
                worker.execute { runCatching { look(app) }.onFailure { Log.i("Valley", "SHOT ${it.javaClass.simpleName}") } }
            }
        }.also { cr.registerContentObserver(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, true, it) }
    }

    private fun look(app: Context) {
        val id = Photos.shot(app) ?: return
        if (id == last) return
        last = id
        ClipStore.ask(app, "image", Photos.uri(id).toString())
    }
}
