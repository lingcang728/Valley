package local.valley.voice

import android.app.Notification
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Context
import android.content.pm.ApplicationInfo
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.Executors

/** 手机通知显示到电脑：只在和电脑连着时送，不存、不补发；静默的、常驻的、系统标了保密的都不送。 */
class Notes : NotificationListenerService() {
    private val worker = Executors.newSingleThreadExecutor { r -> Thread(r, "valley-notes").apply { isDaemon = true } }
    private val queue = ConcurrentLinkedQueue<JSONObject>()
    /** 同一条通知常常反复更新，内容没变就不再送。 */
    private val sent = object : LinkedHashMap<String, Int>() {
        override fun removeEldestEntry(e: MutableMap.MutableEntry<String, Int>?) = size > 60
    }

    override fun onNotificationPosted(n: StatusBarNotification, map: RankingMap) {
        if (n.packageName == packageName || !Store(this).notes || !PhoneLink.linked) return
        val x = n.notification
        if (n.isOngoing || x.flags and (Notification.FLAG_GROUP_SUMMARY or Notification.FLAG_FOREGROUND_SERVICE) != 0) return
        if (x.visibility == Notification.VISIBILITY_SECRET || x.category in QUIET) return
        val r = Ranking()
        if (map.getRanking(n.key, r) && r.importance < NotificationManager.IMPORTANCE_DEFAULT) return
        val title = x.extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty().trim().take(80)
        val text = (x.extras.getCharSequence(Notification.EXTRA_BIG_TEXT) ?: x.extras.getCharSequence(Notification.EXTRA_TEXT))?.toString().orEmpty().trim().take(300)
        if (title.isEmpty() && text.isEmpty()) return
        val mark = (title + "\n" + text).hashCode()
        if (sent.put(n.key, mark) == mark) return
        val app = x.extras.getParcelable("android.appInfo", ApplicationInfo::class.java)?.loadLabel(packageManager)?.toString().orEmpty()
        queue.add(JSONObject().put("app", app).put("title", title).put("text", text))
        worker.execute {
            val all = JSONArray()
            while (true) all.put(queue.poll() ?: break)
            if (all.length() > 0) runCatching {
                Direct.open(this, "note") {
                    it.send(JSONObject().put("notes", all))
                    it.flush()
                    it.read()
                }
            }
        }
    }

    override fun onDestroy() {
        worker.shutdown()
        super.onDestroy()
    }

    companion object {
        private val QUIET = setOf(Notification.CATEGORY_TRANSPORT, Notification.CATEGORY_PROGRESS, Notification.CATEGORY_SERVICE, Notification.CATEGORY_NAVIGATION)
        fun me(ctx: Context) = ComponentName(ctx, Notes::class.java)
        fun granted(ctx: Context) = ctx.getSystemService(NotificationManager::class.java).isNotificationListenerAccessGranted(me(ctx))
    }
}
