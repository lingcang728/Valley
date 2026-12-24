package local.valley.voice

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Handler
import android.os.Looper
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * 手机端云同步统一调度器（单后台线程，断网超时绝不阻塞录音与出字）：
 * - 区分总开关（syncEnabled）与自动同步开关（syncAuto）：总开关关时绝不发请求；
 * - 并发触发自动合并，在途期间有新改动会在本轮完成后自动补跑一轮；
 * - 401（令牌不对）暂停自动重试直到用户更新令牌或点手动同步，避免死循环；
 * - 断网失败后监听网络恢复，连上网自动补传待传队列。
 */
object SyncManager {
    private val worker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "valley-sync").apply { isDaemon = true }
    }
    private val main = Handler(Looper.getMainLooper())
    private val lock = Any()
    private var delayed: Runnable? = null
    private var rerunRequested = false
    @Volatile private var retryAt = 0L
    private val pendingCallbacks = ArrayList<(Result<JSONObject>) -> Unit>()

    @Volatile var syncing: Boolean = false
        private set

    @Volatile var authFailed: Boolean = false
        private set

    @Volatile private var waitingNetwork: Boolean = false
    private var netCallback: ConnectivityManager.NetworkCallback? = null

    /** 只为已收到重试时间的请求登记一次系统任务，进程被回收后仍可补传。 */
    fun restoreRetry(context: Context) {
        val store = Store(context)
        if (!store.syncEnabled || !store.syncAuto || !store.hasSyncToken) return
        val state = runCatching { JSONObject(Core.syncState()) }.getOrNull() ?: return
        val at = state.optLong("retry_at")
        if (at <= 0L) return
        retryAt = at
        val jobs = context.getSystemService(JobScheduler::class.java)
        val id = 12501
        if (jobs.getPendingJob(id)?.extras?.getLong("at") == at) return
        val job = JobInfo.Builder(id, ComponentName(context, SyncRetryJob::class.java))
            .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
            .setMinimumLatency((at - System.currentTimeMillis()).coerceAtLeast(1L))
            .setExtras(android.os.PersistableBundle().apply { putLong("at", at) })
            .build()
        runCatching { jobs.schedule(job) }
    }

    fun pair(context: Context, qr: JSONObject, done: (Result<JSONObject>) -> Unit) {
        val ctx = context.applicationContext
        worker.execute {
            val result = runCatching {
                Core.ensureStoreSync(ctx)
                LanClient.sync(ctx, Store(ctx), qr)
            }
            main.post { done(result) }
        }
    }

    fun clearAuthError() {
        authFailed = false
    }

    fun triggerAfter(context: Context, delayMs: Long = 2000L) {
        val appCtx = context.applicationContext
        val store = Store(appCtx)
        if ((!store.syncEnabled || authFailed) && !store.paired || !store.syncAuto) return
        delayed?.let { main.removeCallbacks(it) }
        val r = Runnable { triggerNow(appCtx, manual = false) }
        delayed = r
        main.postDelayed(r, delayMs)
    }

    fun triggerNow(
        context: Context,
        manual: Boolean = false,
        cloudOnly: Boolean = false,
        onDone: ((Result<JSONObject>) -> Unit)? = null,
    ) {
        val appCtx = context.applicationContext
        val store = Store(appCtx)
        if (!store.syncEnabled && !store.paired) {
            if (onDone != null) main.post { onDone(Result.failure(IllegalStateException("云同步已关闭"))) }
            return
        }
        if (!manual && (!store.syncAuto || authFailed && !store.paired)) {
            if (onDone != null) {
                val msg = if (authFailed) "同步令牌不对，请在设置中更新" else "自动同步已暂停"
                main.post { onDone(Result.failure(IllegalStateException(msg))) }
            }
            return
        }
        if (!store.hasSyncToken && !store.paired) {
            if (onDone != null) main.post { onDone(Result.failure(IllegalStateException("请先填写同步令牌"))) }
            return
        }
        if (!store.paired && !manual && retryAt > System.currentTimeMillis()) {
            if (onDone != null) main.post { onDone(Result.failure(IllegalStateException("等待云同步额度恢复"))) }
            return
        }
        if (manual) {
            authFailed = false
        }

        val shouldStart: Boolean
        synchronized(lock) {
            if (onDone != null) pendingCallbacks.add(onDone)
            if (syncing) {
                rerunRequested = true
                shouldStart = false
            } else {
                syncing = true
                rerunRequested = false
                shouldStart = true
            }
        }
        if (!shouldStart) return

        worker.execute { runLoop(appCtx, cloudOnly) }
    }

    private fun runLoop(appCtx: Context, cloudOnly: Boolean) {
        val store = Store(appCtx)
        while (true) {
            store.bumpSync()
            val result = runCatching {
                Core.ensureStoreSync(appCtx)
                if (!cloudOnly && store.paired) {
                    val local = runCatching { LanClient.sync(appCtx, store) }
                    if (local.isSuccess) return@runCatching local.getOrThrow()
                    if (store.lanLast != 0L) store.lanLast = 0L
                    if (!store.syncEnabled) throw local.exceptionOrNull()!!
                }
                check(store.syncEnabled) { "云同步已关闭" }
                check(!authFailed) { "同步令牌不对" }
                check(retryAt <= System.currentTimeMillis()) { "今日云同步额度已用完" }
                val token = store.syncToken
                check(token.isNotBlank()) { "请先填写同步令牌" }
                val obj = JSONObject(Core.syncNow(store.syncUrl, token))
                val error = obj.optString("error")
                check(error.isEmpty()) { error }
                authFailed = false
                retryAt = 0L
                if (obj.optBoolean("history_changed")) store.bumpHistory()
                if (obj.optBoolean("words_changed")) store.bumpWords()
                obj
            }
            val err = result.exceptionOrNull()?.message.orEmpty()
            when {
                err.contains("额度") -> {
                    unregisterNetworkWatch(appCtx)
                    if (retryAt <= System.currentTimeMillis()) restoreRetry(appCtx)
                }
                err.contains("令牌") -> {
                    authFailed = true
                    unregisterNetworkWatch(appCtx)
                }
                err.contains("连不上") || err.contains("超时") -> registerNetworkWatch(appCtx)
                else -> unregisterNetworkWatch(appCtx)
            }
            val callbacks = synchronized(lock) {
                val again = rerunRequested && result.isSuccess
                rerunRequested = false
                if (again) null else {
                    syncing = false
                    pendingCallbacks.toList().also { pendingCallbacks.clear() }
                }
            } ?: continue
            store.bumpSync()
            main.post { callbacks.forEach { it(result) } }
            return
        }
    }

    private fun registerNetworkWatch(appCtx: Context) {
        if (waitingNetwork) return
        val cm = runCatching { appCtx.getSystemService(ConnectivityManager::class.java) }.getOrNull() ?: return
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                val caps = runCatching { cm.getNetworkCapabilities(network) }.getOrNull()
                if (caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true) {
                    val store = Store(appCtx)
                    if (store.syncEnabled && store.syncAuto && !authFailed) {
                        triggerAfter(appCtx, 1200L)
                    }
                }
            }
        }
        runCatching {
            cm.registerDefaultNetworkCallback(cb)
            netCallback = cb
            waitingNetwork = true
        }
    }

    private fun unregisterNetworkWatch(appCtx: Context) {
        val cb = netCallback ?: return
        netCallback = null
        waitingNetwork = false
        runCatching {
            appCtx.getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(cb)
        }
    }
}


/** 到期且联网后由 Android 唤起，仍遵守用户的两个同步开关。 */
class SyncRetryJob : JobService() {
    private var active: JobParameters? = null

    override fun onStartJob(params: JobParameters): Boolean {
        val store = Store(this)
        if (!store.syncEnabled || !store.syncAuto || !store.hasSyncToken) return false
        active = params
        SyncManager.triggerNow(this, cloudOnly = true) { result ->
            if (active === params) {
                active = null
                val error = result.exceptionOrNull()?.message.orEmpty()
                jobFinished(params, error.contains("连不上") || error.contains("超时"))
            }
        }
        return true
    }

    override fun onStopJob(params: JobParameters): Boolean {
        active = null
        return true
    }
}
