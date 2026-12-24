package local.valley.voice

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
    private val pendingCallbacks = ArrayList<(Result<JSONObject>) -> Unit>()

    @Volatile var syncing: Boolean = false
        private set

    @Volatile var authFailed: Boolean = false
        private set

    @Volatile private var waitingNetwork: Boolean = false
    private var netCallback: ConnectivityManager.NetworkCallback? = null

    fun clearAuthError() {
        authFailed = false
    }

    fun triggerAfter(context: Context, delayMs: Long = 2000L) {
        val appCtx = context.applicationContext
        val store = Store(appCtx)
        if (!store.syncEnabled || !store.syncAuto || authFailed) return
        delayed?.let { main.removeCallbacks(it) }
        val r = Runnable { triggerNow(appCtx, manual = false) }
        delayed = r
        main.postDelayed(r, delayMs)
    }

    fun triggerNow(
        context: Context,
        manual: Boolean = false,
        onDone: ((Result<JSONObject>) -> Unit)? = null,
    ) {
        val appCtx = context.applicationContext
        val store = Store(appCtx)
        if (!store.syncEnabled) {
            if (onDone != null) main.post { onDone(Result.failure(IllegalStateException("云同步已关闭"))) }
            return
        }
        if (!manual && (!store.syncAuto || authFailed)) {
            if (onDone != null) {
                val msg = if (authFailed) "同步令牌不对，请在设置中更新" else "自动同步已暂停"
                main.post { onDone(Result.failure(IllegalStateException(msg))) }
            }
            return
        }
        if (store.syncToken.isBlank()) {
            if (onDone != null) main.post { onDone(Result.failure(IllegalStateException("请先填写同步令牌"))) }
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

        worker.execute { runLoop(appCtx) }
    }

    private fun runLoop(appCtx: Context) {
        var lastResult: Result<JSONObject> = Result.failure(IllegalStateException("未执行同步"))
        while (true) {
            val store = Store(appCtx)
            if (!store.syncEnabled) {
                lastResult = Result.failure(IllegalStateException("云同步已关闭"))
                break
            }
            val token = store.syncToken
            if (token.isBlank()) {
                lastResult = Result.failure(IllegalStateException("请先填写同步令牌"))
                break
            }
            Core.ensureStoreSync(appCtx)
            store.bumpSync()
            val raw = runCatching { Core.syncNow(store.syncUrl, token) }.getOrDefault("""{"error":"同步异常"}""")
            val obj = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject().put("error", "同步返回解析失败")
            val err = obj.optString("error")
            if (err.isEmpty()) {
                authFailed = false
                unregisterNetworkWatch(appCtx)
                if (obj.optBoolean("history_changed")) store.bumpHistory()
                if (obj.optBoolean("words_changed")) store.bumpWords()
                lastResult = Result.success(obj)
            } else {
                if (err.contains("令牌")) {
                    authFailed = true
                    unregisterNetworkWatch(appCtx)
                } else {
                    registerNetworkWatch(appCtx)
                }
                lastResult = Result.failure(RuntimeException(err))
            }

            val runAgain: Boolean
            synchronized(lock) {
                if (rerunRequested && err.isEmpty()) {
                    rerunRequested = false
                    runAgain = true
                } else {
                    rerunRequested = false
                    syncing = false
                    runAgain = false
                }
            }
            store.bumpSync()
            if (!runAgain) break
        }

        val callbacks: List<(Result<JSONObject>) -> Unit>
        synchronized(lock) {
            callbacks = pendingCallbacks.toList()
            pendingCallbacks.clear()
        }
        if (callbacks.isNotEmpty()) {
            main.post { callbacks.forEach { it(lastResult) } }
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
