package local.valley.voice

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.drawable.Icon
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import kotlin.concurrent.thread

/** 系统分享菜单里的「发到电脑」：没有界面，抄完就关，结果用一条提示说。 */
class ShareActivity : Activity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        val app = applicationContext
        val main = Handler(Looper.getMainLooper())
        fun say(t: String) = main.post { Toast.makeText(app, t, Toast.LENGTH_LONG).show() }
        if (state != null) return finish()
        if (!Store(app).paired) {
            say("先在山谷的设置里和电脑配对")
            return finish()
        }
        val uris = streams()
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString().orEmpty()
        if (uris.isEmpty()) {
            if (text.isBlank()) say("没有能发的内容")
            else thread(name = "valley-share") {
                val kept = ClipStore.ask(app, "text", text).optJSONObject("clip") != null
                say(if (kept) "文字已发到电脑剪贴板" else "剪贴板历史关着，没有发")
            }
            return finish()
        }
        if (uris.size > 1) say("正在准备 ${uris.size} 个文件")
        thread(name = "valley-share") {
            val n = Outbox.add(app, uris)
            offer(app)
            main.post(::finish)
            if (n == 0) {
                say("这些文件读不了")
                return@thread
            }
            val lost = if (n < uris.size) "，有 ${uris.size - n} 个没能读出来" else ""
            Outbox.soon(app) { ok -> say(if (ok) "电脑收到了 $n 个，直接粘贴就行$lost" else "电脑没连上，回到家里 Wi-Fi 自动补发$lost") }
        }
    }

    /** 只收别的应用给的内容链接；指向山谷自己文件的不收，免得被人借手把私有文件发出去。 */
    private fun streams(): List<Uri> {
        val one = intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        val many = if (intent.action == Intent.ACTION_SEND_MULTIPLE) intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java).orEmpty() else emptyList()
        return (listOfNotNull(one) + many).distinct().filter { it.scheme == "content" && it.authority?.substringAfter('@')?.startsWith(packageName) == false }
    }

    companion object {
        /** 让「发到电脑」能直接排进系统分享面板第一行；每用一次就报一次，系统按使用次数往前排。 */
        fun offer(app: Context) {
            val manager = app.getSystemService(ShortcutManager::class.java) ?: return
            if (!Store(app).paired) return manager.removeDynamicShortcuts(listOf("to-pc"))
            runCatching {
                manager.pushDynamicShortcut(
                    ShortcutInfo.Builder(app, "to-pc")
                        .setShortLabel(app.getString(R.string.share_name))
                        .setIcon(Icon.createWithResource(app, app.applicationInfo.icon))
                        .setCategories(setOf("local.valley.voice.TO_PC"))
                        .setIntent(Intent(app, MainActivity::class.java).setAction(Intent.ACTION_MAIN))
                        .setLongLived(true)
                        .build(),
                )
            }
        }
    }
}
