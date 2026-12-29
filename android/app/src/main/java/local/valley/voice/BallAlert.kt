package local.valley.voice

import android.Manifest
import android.accessibilityservice.AccessibilityServiceInfo
import android.app.Activity
import android.app.ActivityManager
import android.app.AppOpsManager
import android.app.ApplicationExitInfo
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.PowerManager
import android.os.Process
import android.provider.Settings
import android.view.accessibility.AccessibilityManager

/** 悬浮球无障碍服务的真实运行状态。 */
enum class A11yState {
    /** 系统已启用且 BallService 正在进程内真实绑定运行。 */
    RUNNING,
    /** 系统设置里仍勾着开启，但服务已被系统杀掉/断开（ColorOS 常见故障态）。 */
    FAULTED,
    /** 系统设置里未开启。 */
    DISABLED,
}

/**
 * 悬浮球无障碍保活与掉线提醒：
 * - 同时核对 `Settings.Secure`、`AccessibilityManager` 活跃服务列表与 `BallService.running`，
 *   杜绝「服务已被系统杀掉，界面却显示已就绪」的假阳性；
 * - 提供一键申请「后台无限制运行」（电池优化白名单），从根因避免 ColorOS Athena `o-kill`；
 * - 服务断开（onUnbind）或被强杀后由轻量巡检 Job 发现时，发一次高优先级通知直达无障碍设置，
 *   服务恢复后自动撤回通知，绝不刷屏。
 */
object BallAlert {
    private const val CHANNEL_ID = "valley_service"
    private const val NOTIF_ID = 12601
    private const val WATCH_JOB_ID = 12602
    const val REQ_NOTIFICATIONS = 703

    fun checkA11yState(context: Context): A11yState {
        val pkg = context.packageName
        val inSecure = Settings.Secure.getString(
            context.contentResolver,
            Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
        ).orEmpty().split(':').any { it.startsWith("$pkg/") }

        val am = runCatching { context.getSystemService(AccessibilityManager::class.java) }.getOrNull()
        val inActive = runCatching {
            am?.getEnabledAccessibilityServiceList(AccessibilityServiceInfo.FEEDBACK_ALL_MASK)
                ?.any { it.resolveInfo?.serviceInfo?.packageName == pkg } == true
        }.getOrDefault(false)

        return when {
            BallService.running && (inActive || inSecure) -> A11yState.RUNNING
            inSecure -> A11yState.FAULTED
            else -> A11yState.DISABLED
        }
    }

    fun isBatteryUnrestricted(context: Context): Boolean = runCatching {
        context.getSystemService(PowerManager::class.java)
            ?.isIgnoringBatteryOptimizations(context.packageName) == true
    }.getOrDefault(false)

    /**
     * ColorOS 应用详情里的「允许完全后台行为」会放行 `RUN_ANY_IN_BACKGROUND` appop；
     * 不能再拿 24 小时内历史 o-kill 记录当条件，否则用户已经开好后仍会被一直催。
     */
    fun isFullBackgroundAllowed(context: Context): Boolean = runCatching {
        val ops = context.getSystemService(AppOpsManager::class.java) ?: return false
        // 该 op 的常量在公开 SDK 里是隐藏的，直接使用平台字符串。
        ops.unsafeCheckOpNoThrow(
            "android:run_any_in_background",
            Process.myUid(),
            context.packageName,
        ) == AppOpsManager.MODE_ALLOWED
    }.getOrDefault(false)

    fun hasNotificationPermission(context: Context): Boolean =
        context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    fun openBatteryWhitelist(activity: Activity) {
        val direct = Intent(
            Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
            Uri.parse("package:${activity.packageName}"),
        )
        if (runCatching { activity.startActivity(direct) }.isFailure) {
            runCatching { activity.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)) }
        }
    }

    /**
     * 尝试直接重新开启山谷的悬浮球无障碍服务（需要系统授予 WRITE_SECURE_SETTINGS，可在本机用 adb 一次性授权）。
     * 没有权限时返回 false，由调用方回退到系统无障碍设置页。
     */
    fun tryEnableAccessibility(context: Context): Boolean = runCatching {
        val cr = context.contentResolver
        val comp = ComponentName(context, BallService::class.java).flattenToString()
        val cur = Settings.Secure.getString(cr, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES).orEmpty()
        val parts = cur.split(':').filter { it.isNotBlank() }.toMutableList()
        val own = ComponentName(context, BallService::class.java)
        val others = parts.filterNot { ComponentName.unflattenFromString(it) == own }
        val key = Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES
        if (!BallService.running && others.size != parts.size) {
            if (!Settings.Secure.putString(cr, key, others.joinToString(":"))) return false
        }
        try {
            check(Settings.Secure.putString(cr, key, (others + comp).joinToString(":")))
            Settings.Secure.putInt(cr, Settings.Secure.ACCESSIBILITY_ENABLED, 1)
        } catch (e: Exception) {
            Settings.Secure.putString(cr, key, cur)
            false
        }
    }.getOrDefault(false)

    /** 先尝试自动恢复无障碍；没有权限再打开系统无障碍设置页。 */
    fun openAccessibilitySettings(context: Context): Boolean {
        if (tryEnableAccessibility(context)) return true
        val intent = Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS).apply {
            if (context !is Activity) addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        runCatching { context.startActivity(intent) }
        return false
    }

    /** ColorOS 等系统：标准电池白名单已开仍被强杀时，引导到应用详情开启「完全后台行为 / 自启动」。 */
    fun openAppDetailsSettings(context: Context) {
        val intent = Intent(
            Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            Uri.parse("package:${context.packageName}"),
        ).apply {
            if (context !is Activity) addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        runCatching { context.startActivity(intent) }
    }

    /** 最近 24 小时是否被系统强杀（如 ColorOS o-kill / LMK），用于更准确说明掉线原因。 */
    fun wasRecentlyKilledBySystem(context: Context): Boolean = runCatching {
        val am = context.getSystemService(ActivityManager::class.java) ?: return false
        val cutoff = System.currentTimeMillis() - 24L * 3600_000L
        am.getHistoricalProcessExitReasons(context.packageName, 0, 3).any { info ->
            info.timestamp >= cutoff && (
                info.reason == ApplicationExitInfo.REASON_OTHER ||
                    info.reason == ApplicationExitInfo.REASON_LOW_MEMORY
                )
        }
    }.getOrDefault(false)

    fun notifyDropped(context: Context, detail: String) {
        if (!hasNotificationPermission(context)) return
        val nm = runCatching { context.getSystemService(NotificationManager::class.java) }.getOrNull() ?: return
        val channel = NotificationChannel(
            CHANNEL_ID,
            "悬浮球服务提醒",
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = "当悬浮球无障碍服务被系统断开时及时提醒恢复"
        }
        nm.createNotificationChannel(channel)

        val openSettings = PendingIntent.getActivity(
            context,
            NOTIF_ID,
            Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notif = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle("山谷悬浮球无障碍已掉线")
            .setContentText(detail)
            .setStyle(Notification.BigTextStyle().bigText(detail))
            .setContentIntent(openSettings)
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_STATUS)
            .build()
        runCatching { nm.notify(NOTIF_ID, notif) }
    }

    fun clearDroppedAlert(context: Context) {
        runCatching {
            context.getSystemService(NotificationManager::class.java)?.cancel(NOTIF_ID)
        }
    }

    /** 登记 15 分钟周期的极轻巡检 Job：服务正常时 1ms 返回；被系统强杀掉线时补发提醒通知。 */
    fun scheduleWatchdog(context: Context) {
        val jobs = runCatching { context.getSystemService(JobScheduler::class.java) }.getOrNull() ?: return
        if (jobs.getPendingJob(WATCH_JOB_ID) != null) return
        val info = JobInfo.Builder(WATCH_JOB_ID, ComponentName(context, AccessibilityWatchJob::class.java))
            .setPeriodic(15 * 60_000L)
            .build()
        runCatching { jobs.schedule(info) }
    }

    fun cancelWatchdog(context: Context) {
        runCatching { context.getSystemService(JobScheduler::class.java)?.cancel(WATCH_JOB_ID) }
    }
}

/** 仅在用户曾经启用无障碍的前提下做极轻巡检，捕捉 ColorOS 后台 SIGKILL（不触发 onDestroy）导致的静默掉线。 */
class AccessibilityWatchJob : JobService() {
    private val handler = android.os.Handler(android.os.Looper.getMainLooper())
    override fun onStartJob(params: JobParameters): Boolean {
        val store = Store(this)
        if (!store.a11yEverEnabled) {
            BallAlert.cancelWatchdog(this)
            return false
        }
        when (BallAlert.checkA11yState(this)) {
            A11yState.RUNNING -> {
                store.a11yDropNotified = false
                BallAlert.clearDroppedAlert(this)
            }
            A11yState.FAULTED -> {
                if (BallAlert.tryEnableAccessibility(this)) {
                    handler.postDelayed({
                        if (BallAlert.checkA11yState(this) == A11yState.RUNNING) {
                            store.a11yDropNotified = false
                            BallAlert.clearDroppedAlert(this)
                        } else if (!store.a11yDropNotified) {
                            store.a11yDropNotified = true
                            BallAlert.notifyDropped(this, "未能恢复悬浮球，请检查无障碍设置。")
                        }
                        jobFinished(params, false)
                    }, 3000)
                    return true
                }
                if (!store.a11yDropNotified) {
                    store.a11yDropNotified = true
                    BallAlert.notifyDropped(
                        this,
                        "悬浮球服务被系统清理导致掉线，点此进入无障碍设置先关闭再重新开启。",
                    )
                }
            }
            A11yState.DISABLED -> {
                if (!store.a11yDropNotified) {
                    store.a11yDropNotified = true
                    BallAlert.notifyDropped(
                        this,
                        "悬浮球无障碍服务已关闭，悬浮球暂时无法出现，点此重新开启。",
                    )
                }
            }
        }
        return false
    }

    override fun onStopJob(params: JobParameters): Boolean {
        handler.removeCallbacksAndMessages(null)
        return false
    }
}
