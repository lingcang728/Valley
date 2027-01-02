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
 * 手机上的录音纪要。手机只管录：`minutes/<编号>/audio.aac` 和 `meta.json`；
 * 回到家里 Wi-Fi 时把录音送给电脑转写、写纪要，再把写好的取回来存成 `full.json`。
 * 电脑上自己录的那些也会取回来，只是没有声音。
 */
object Minutes {
    const val CHANGED = "minutes"
    private val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "valley-minutes").apply { isDaemon = true } }
    private val queued = AtomicBoolean()

    /** 页面开着时，有变化就叫它刷新。 */
    @Volatile var onChange: (() -> Unit)? = null

    fun root(ctx: Context) = File(ctx.filesDir, "minutes").apply { mkdirs() }

    /** 编号只会是数字，别的不认。 */
    fun dir(ctx: Context, id: String): File? = id.takeIf { it.matches(Regex("\\d{1,20}")) }?.let { File(root(ctx), it) }

    private fun read(f: File) = runCatching { JSONObject(f.readText()) }.getOrNull()

    fun write(f: File, o: JSONObject) {
        val tmp = File(f.path + ".tmp")
        tmp.writeText(o.toString())
        if (!tmp.renameTo(f)) throw IOException("存不下来")
    }

    fun audio(ctx: Context, id: String): File? = dir(ctx, id)?.let { File(it, "audio.aac") }?.takeIf { it.length() > 0 }

    private fun meta(d: File): JSONObject? = read(File(d, "full.json")) ?: read(File(d, "meta.json"))

    private fun all(ctx: Context) = root(ctx).listFiles { f -> f.isDirectory && f.name.all(Char::isDigit) }.orEmpty().sortedByDescending { it.name.toLong() }

    fun list(ctx: Context) = JSONArray(all(ctx).mapNotNull { d ->
        if (File(d, "gone").exists()) return@mapNotNull null
        meta(d)?.let { m ->
            listOf("sentences", "blocks", "summary").forEach(m::remove)
            live(d.name, m)
        }
    })

    fun get(ctx: Context, id: String): JSONObject? {
        val d = dir(ctx, id) ?: return null
        val m = meta(d) ?: return null
        if (!m.has("sentences")) m.put("sentences", JSONArray()).put("blocks", JSONArray()).put("summary", JSONObject.NULL).put("noted", 0).put("missed", 0)
        return live(id, m).put("audio", audio(ctx, id) != null && RecordService.now?.id != id).put("can_write", false)
    }

    private fun live(id: String, m: JSONObject): JSONObject {
        val r = RecordService.now
        if (r?.id == id) m.put("state", "recording").put("ms", r.ms()).put("paused", r.paused)
        // 录到一半应用被杀：录下的部分还在，当作录完。
        else if (m.optString("state") == "recording") m.put("state", "done")
        return m
    }

    fun create(id: String, at: Long) = JSONObject()
        .put("id", id).put("title", "").put("created", at).put("ms", 0).put("state", "recording").put("source", "phone")
        .put("note", "").put("brief", "").put("cost", 0).put("paused", false).put("percent", 0)

    /** 手机上删掉：声音和文字都删，留个记号，电脑不再给；电脑上那份不动。 */
    fun delete(ctx: Context, id: String) {
        val d = dir(ctx, id) ?: return
        if (RecordService.now?.id == id) return
        d.listFiles()?.forEach { it.delete() }
        File(d, "gone").createNewFile()
        onChange?.invoke()
    }

    fun soon(context: Context) {
        val app = context.applicationContext
        if (!queued.compareAndSet(false, true)) return
        worker.execute {
            queued.set(false)
            runCatching { Direct.open(app, "minutes") { exchange(app, it) } }.onFailure { Log.i("Valley", "MINUTES ${it.javaClass.simpleName}") }
        }
    }

    private fun exchange(ctx: Context, io: Direct) {
        val have = JSONObject()
        val files = JSONArray()
        for (d in all(ctx)) {
            if (RecordService.now?.id == d.name) continue
            if (File(d, "gone").exists()) {
                have.put(d.name, Long.MAX_VALUE)
                continue
            }
            read(File(d, "full.json"))?.let { have.put(d.name, it.optLong("updated")) }
            if (!File(d, "sent").exists()) audio(ctx, d.name)?.let { files.put(JSONObject().put("id", d.name).put("bytes", it.length())) }
        }
        io.send(JSONObject().put("have", have).put("files", files))
        io.flush()
        val got = io.read()
        val ids = got.getJSONArray("ids").let { a -> (0 until a.length()).map(a::getString) }.toSet()
        val docs = got.getJSONArray("docs")
        for (i in 0 until docs.length()) {
            val doc = docs.getJSONObject(i)
            val d = dir(ctx, doc.getString("id")) ?: continue
            d.mkdirs()
            write(File(d, "full.json"), doc)
        }
        // 电脑上删掉的，手机上已经送到过的也跟着删。
        for (d in all(ctx)) if (d.name !in ids && (File(d, "sent").exists() || audio(ctx, d.name) == null) && RecordService.now?.id != d.name) d.deleteRecursively()
        val want = got.getJSONArray("want")
        for (i in 0 until want.length()) {
            val id = want.getString(i)
            val f = audio(ctx, id) ?: return
            f.inputStream().use { it.copyTo(io.output) }
            io.flush()
            if (!io.read().optBoolean("ok")) return
            File(f.parentFile, "sent").createNewFile()
        }
        // 电脑已经有了的（上次送完没收到回音）也算送到。
        for (i in 0 until files.length()) files.getJSONObject(i).getString("id").let { if (it in ids) File(dir(ctx, it), "sent").createNewFile() }
        Log.i("Valley", "MINUTES docs=${docs.length()} sent=${want.length()}")
        if (docs.length() + want.length() > 0) onChange?.invoke()
    }
}
