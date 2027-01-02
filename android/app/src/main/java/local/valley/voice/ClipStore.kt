package local.valley.voice

import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.database.MatrixCursor
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileNotFoundException

/** 剪贴板历史里的一条。[body] 在列表里只有开头一截。 */
class Clip(val id: String, val image: Boolean, val body: String, val mime: String, val at: Long, val device: String, val pinned: Boolean) {
    companion object {
        fun of(o: JSONObject) = Clip(o.getString("id"), o.getString("kind") == "image", o.optString("body"), o.optString("mime"), o.optLong("at"), o.optString("device"), o.optBoolean("pinned"))
    }
}

/**
 * 剪贴板历史的唯一入口，待在主进程：键盘进程用 [call] 存取，别的应用粘贴图片时从 [openFile] 取。
 * 内容都在 Rust 那份 `clips.sqlite3`，和电脑端同一套规则。
 */
class ClipStore : ContentProvider() {
    override fun onCreate() = true

    override fun call(method: String, arg: String?, extras: Bundle?): Bundle? {
        val ctx = context ?: return null
        // 图片出口给过别的应用读权限，增删查只认自己人。
        if (android.os.Binder.getCallingUid() != android.os.Process.myUid()) throw SecurityException()
        val token = android.os.Binder.clearCallingIdentity()
        try {
            return Bundle().apply { putString("json", run(ctx, method, arg.orEmpty(), extras).toString()) }
        } finally {
            android.os.Binder.restoreCallingIdentity(token)
        }
    }

    private fun run(ctx: Context, method: String, arg: String, extras: Bundle?): JSONObject {
        val store = Store(ctx)
        return when (method) {
            "text", "image" -> {
                if (!store.clipHistory) return JSONObject()
                val got = if (method == "text") op(ctx, "text", JSONObject().put("body", arg)) else keep(ctx, Uri.parse(arg))
                if (got.optJSONObject("clip") != null) {
                    told(ctx)
                    ClipSync.soon(ctx)
                }
                got
            }
            "pin" -> op(ctx, "pin", JSONObject().put("id", arg).put("on", extras?.getBoolean("on") == true)).also { ClipSync.soon(ctx) }
            "delete" -> op(ctx, "delete", JSONObject().put("id", arg)).also { ClipSync.soon(ctx) }
            "clear" -> op(ctx, "clear", JSONObject()).also { ClipSync.soon(ctx) }
            "pull" -> JSONObject().also { ClipSync.soon(ctx) }
            "list" -> if (store.clipHistory) op(ctx, "list", JSONObject().put("query", arg).put("limit", 120).put("cut", 300)) else JSONObject().put("off", true)
            "latest" -> if (store.clipHistory) op(ctx, "list", JSONObject().put("query", "").put("limit", 1).put("cut", 300).put("newest", true)) else JSONObject()
            "get" -> op(ctx, "get", JSONObject().put("id", arg))
            else -> JSONObject()
        }
    }

    /** 图片原样留着；太大、带旋转、不是 PNG / JPEG 的，转正后存成 JPEG，电脑那边才都打得开。 */
    private fun keep(ctx: Context, uri: Uri): JSONObject {
        val raw = runCatching {
            ctx.contentResolver.openInputStream(uri)?.use { s -> s.readNBytes(RAW_MAX + 1) }
        }.getOrNull()?.takeIf { it.size in 1..RAW_MAX } ?: return JSONObject()
        val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(raw, 0, raw.size, o)
        var data = raw
        var mime = o.outMimeType.orEmpty()
        var w = o.outWidth
        var h = o.outHeight
        val turned = mime == "image/jpeg" && runCatching {
            android.media.ExifInterface(raw.inputStream()).getAttributeInt(android.media.ExifInterface.TAG_ORIENTATION, 1)
        }.getOrDefault(1) > 1
        if (mime !in setOf("image/png", "image/jpeg") || raw.size > KEEP_MAX || turned) {
            val bmp = runCatching {
                ImageDecoder.decodeBitmap(ImageDecoder.createSource(java.nio.ByteBuffer.wrap(raw))) { d, info, _ ->
                    d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                    val long = maxOf(info.size.width, info.size.height)
                    if (long > SIDE) d.setTargetSize((info.size.width.toLong() * SIDE / long).toInt().coerceAtLeast(1), (info.size.height.toLong() * SIDE / long).toInt().coerceAtLeast(1))
                }
            }.getOrNull() ?: return JSONObject()
            data = ByteArrayOutputStream().also { bmp.compress(if (bmp.hasAlpha()) Bitmap.CompressFormat.PNG else Bitmap.CompressFormat.JPEG, 92, it) }.toByteArray()
            mime = if (bmp.hasAlpha()) "image/png" else "image/jpeg"
            w = bmp.width
            h = bmp.height
            bmp.recycle()
        }
        val tmp = File.createTempFile("clip", null, ctx.cacheDir)
        return try {
            tmp.writeBytes(data)
            op(ctx, "image", JSONObject().put("path", tmp.path).put("mime", mime).put("w", w).put("h", h))
        } finally {
            tmp.delete()
        }
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        val ctx = context ?: throw FileNotFoundException()
        val id = uri.lastPathSegment.orEmpty()
        if (mode != "r" || !id.matches(ID)) throw FileNotFoundException()
        return ParcelFileDescriptor.open(file(ctx, id), ParcelFileDescriptor.MODE_READ_ONLY)
    }

    private fun row(uri: Uri): JSONObject? {
        val id = uri.lastPathSegment.orEmpty()
        val ctx = context ?: return null
        return if (id.matches(ID)) op(ctx, "get", JSONObject().put("id", id)).optJSONObject("clip") else null
    }

    override fun getType(uri: Uri): String? = row(uri)?.optString("mime")

    override fun query(uri: Uri, projection: Array<out String>?, selection: String?, args: Array<out String>?, order: String?): Cursor {
        val cols = projection ?: arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        val r = row(uri)
        return MatrixCursor(cols).apply {
            if (r != null) addRow(cols.map { c ->
                when (c) {
                    OpenableColumns.DISPLAY_NAME -> "山谷-" + r.optString("id").take(8) + if (r.optString("mime") == "image/png") ".png" else ".jpg"
                    OpenableColumns.SIZE -> r.optLong("bytes")
                    else -> null
                }
            })
        }
    }

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, args: Array<out String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<out String>?) = 0

    companion object {
        private const val RAW_MAX = 48 * 1024 * 1024
        private const val KEEP_MAX = 8 * 1024 * 1024
        private const val SIDE = 4096
        private val ID = Regex("[a-f0-9]{32}")
        val URI: Uri = Uri.parse("content://local.valley.voice.clips")

        /** 山谷自己放进剪贴板的，监听时跳过。 */
        const val OURS = "valley-clip"

        fun file(ctx: Context, id: String) = File(Core.storeDir(ctx), "clips/$id")
        fun uri(id: String): Uri = Uri.withAppendedPath(URI, id)
        fun told(ctx: Context) = ctx.contentResolver.notifyChange(URI, null)

        fun op(ctx: Context, op: String, arg: JSONObject): JSONObject {
            Core.ensureStoreSync(ctx)
            return runCatching { JSONObject(Core.clip(op, arg.toString())) }.getOrElse { JSONObject().put("error", it.message.orEmpty()) }
        }

        // ---- 键盘进程用的，都别在主线程调

        fun ask(ctx: Context, method: String, arg: String = "", extras: Bundle? = null): JSONObject =
            runCatching { JSONObject(ctx.contentResolver.call(URI, method, arg, extras)?.getString("json").orEmpty()) }.getOrDefault(JSONObject())

        fun list(o: JSONObject): List<Clip> = (o.optJSONArray("clips") ?: JSONArray()).let { a -> (0 until a.length()).map { Clip.of(a.getJSONObject(it)) } }

        fun place(ctx: Context, c: Clip) {
            val data = if (c.image) ClipData.newUri(ctx.contentResolver, OURS, uri(c.id)) else ClipData.newPlainText(OURS, c.body)
            ctx.getSystemService(ClipboardManager::class.java).setPrimaryClip(data)
        }
    }
}
