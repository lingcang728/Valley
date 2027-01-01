package local.valley.voice

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.provider.Settings
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService

/** 通知按钮和下拉快捷开关共用的一个动作：球在就收起 / 放出，掉线了就接回来。 */
object BallSwitch {
    const val ONGOING_ID = 12603
    private const val CHANNEL = "valley_running"

    /** 返回 false 表示没有授权、只能去系统设置里手动开。 */
    fun toggle(context: Context): Boolean {
        val store = Store(context)
        if (BallAlert.checkA11yState(context) == A11yState.RUNNING) {
            store.ballPaused = !store.ballPaused
            return true
        }
        store.ballPaused = false
        return BallAlert.tryEnableAccessibility(context)
    }

    fun tapIntent(context: Context): PendingIntent = PendingIntent.getBroadcast(
        context, 1, Intent(context, BallSwitchReceiver::class.java), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )

    fun settingsIntent(context: Context): PendingIntent = PendingIntent.getActivity(
        context, 2, Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )

    fun ongoing(context: Context, paused: Boolean): Notification {
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "悬浮球运行中", NotificationManager.IMPORTANCE_LOW).apply { setShowBadge(false) },
        )
        val open = PendingIntent.getActivity(
            context, 3, Intent(context, MainActivity::class.java), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_mic)
            .setContentTitle(if (paused) "悬浮球已收起" else "悬浮球运行中")
            // 不写正文的话，系统展开时仍留着那一行，中间空一块。
            .setContentText("点一下打开山谷")
            .setContentIntent(open)
            .setOngoing(true)
            .setShowWhen(false)
            .setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
            .addAction(Notification.Action.Builder(null, if (paused) "放出悬浮球" else "收起悬浮球", tapIntent(context)).build())
            .build()
    }

    fun refreshTile(context: Context) =
        TileService.requestListeningState(context, ComponentName(context, BallTile::class.java))
}

class BallSwitchReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        BallSwitch.toggle(context)
    }
}

/** 下拉面板里的开关。主进程被清掉后，系统绑定它时会把进程重新拉起来，点一下就能恢复。 */
class BallTile : TileService() {
    override fun onTileAdded() {
        Store(this).tileAdded = true
    }

    override fun onTileRemoved() {
        Store(this).tileAdded = false
    }

    override fun onStartListening() {
        Store(this).run { if (!tileAdded) tileAdded = true }
        render()
    }

    override fun onClick() {
        if (BallSwitch.toggle(this)) {
            // 无障碍服务重新绑定要一点时间。
            android.os.Handler(mainLooper).postDelayed(::render, 1200)
            render()
        } else {
            startActivityAndCollapse(BallSwitch.settingsIntent(this))
        }
    }

    private fun render() {
        val tile = qsTile ?: return
        val up = BallAlert.checkA11yState(this) == A11yState.RUNNING
        val paused = Store(this).ballPaused
        tile.state = if (up && !paused) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        tile.subtitle = when {
            !up -> "已掉线，点按恢复"
            paused -> "已收起"
            else -> "运行中"
        }
        tile.updateTile()
    }
}
