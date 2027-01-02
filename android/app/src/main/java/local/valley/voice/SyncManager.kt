package local.valley.voice

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Handler
import android.os.Looper
import org.json.JSONObject
import java.net.Inet4Address
import java.util.concurrent.Executors

/** 纯局域网直连状态（不在家 / 电脑未开统一为正常态 WAITING_HOME，不当错误）。 */
enum class LanStatus {
    UNPAIRED,
    SYNCING,
    SYNCED,
    WAITING_HOME,
    UNPAIRED_BY_PC,
    PIN_MISMATCH,
}

/**
 * 纯调度状态机（不依赖 Android 框架，便于 JVM 单元测试完整覆盖 Wi-Fi 恢复、退避重试、去重合并）：
 * - 已配对时监听物理 Wi-Fi 接入（不要求外网，开 VPN 也能触发），接入后延迟 1.5s 去重触发；
 * - 手机先到家、电脑后开机（或电脑已解除配对关闭端口）时，在 Wi-Fi 下开启低功耗被动发现 + 有限 5 阶指数退避（15s→30s→1m→2m→5m，耗尽后停止主动轮询）；
 * - 离开 Wi-Fi 立即停止退避与发现，绝不高频轮询；
 * - 电脑明确撤销配对（Unpaired）或指纹不匹配（PinMismatch）时停止自动重试。
 */
class SyncCoordinator(
    private val isPaired: () -> Boolean,
    private val isWifiAvailable: () -> Boolean,
    private val runSync: () -> LanOutcome,
    private val executeAsync: (() -> Unit) -> Unit,
    private val scheduleDelayed: (delayMs: Long, task: () -> Unit) -> (() -> Unit),
    private val startPassiveDiscovery: (onPcAppeared: () -> Unit) -> (() -> Unit),
    private val onStateChanged: () -> Unit,
    private val backoffMs: LongArray = DEFAULT_BACKOFF_MS,
) {
    private val lock = Any()
    private var delayedCancel: (() -> Unit)? = null
    private var backoffCancel: (() -> Unit)? = null
    private var passiveCancel: (() -> Unit)? = null
    private var rerunRequested = false
    private var backoffIndex = 0
    private val pendingCallbacks = ArrayList<(LanOutcome) -> Unit>()

    @Volatile
    var syncing: Boolean = false
        private set

    @Volatile
    var status: LanStatus = if (isPaired()) LanStatus.WAITING_HOME else LanStatus.UNPAIRED
        private set

    fun onWifiAvailable(debounceMs: Long = WIFI_DEBOUNCE_MS) {
        if (!isPaired()) return
        synchronized(lock) {
            if (status == LanStatus.UNPAIRED_BY_PC) return
            backoffIndex = 0
            backoffCancel?.invoke()
            backoffCancel = null
        }
        triggerAfter(debounceMs)
    }

    fun onWifiLost() {
        val changed: Boolean
        synchronized(lock) {
            cancelTimersLocked()
            stopPassiveLocked()
            backoffIndex = 0
            val next = if (!isPaired()) {
                LanStatus.UNPAIRED
            } else if (status == LanStatus.UNPAIRED_BY_PC || status == LanStatus.PIN_MISMATCH) {
                status
            } else {
                LanStatus.WAITING_HOME
            }
            changed = next != status
            status = next
        }
        if (changed) onStateChanged()
    }

    fun onPaired() {
        synchronized(lock) {
            cancelTimersLocked()
            stopPassiveLocked()
            backoffIndex = 0
            status = LanStatus.SYNCED
        }
        onStateChanged()
    }

    fun onUnpaired() {
        synchronized(lock) {
            cancelTimersLocked()
            stopPassiveLocked()
            backoffIndex = 0
            rerunRequested = false
            status = LanStatus.UNPAIRED
        }
        onStateChanged()
    }

    fun triggerAfter(delayMs: Long = 2000L) {
        if (!isPaired()) return
        synchronized(lock) {
            if (status == LanStatus.UNPAIRED_BY_PC) return
            delayedCancel?.invoke()
            delayedCancel = scheduleDelayed(delayMs) {
                triggerNow(manual = false, onDone = null)
            }
        }
    }

    fun triggerNow(manual: Boolean = false, onDone: ((LanOutcome) -> Unit)? = null) {
        if (!isPaired()) {
            synchronized(lock) { status = LanStatus.UNPAIRED }
            onStateChanged()
            onDone?.invoke(LanOutcome.Unpaired)
            return
        }
        val immediateOutcome: LanOutcome? = synchronized(lock) {
            if (!manual && status == LanStatus.UNPAIRED_BY_PC) {
                return@synchronized LanOutcome.Unpaired
            }
            if (manual) {
                backoffIndex = 0
                if (status == LanStatus.UNPAIRED_BY_PC || status == LanStatus.PIN_MISMATCH) {
                    status = LanStatus.WAITING_HOME
                }
            }
            if (!isWifiAvailable()) {
                cancelTimersLocked()
                stopPassiveLocked()
                status = LanStatus.WAITING_HOME
                return@synchronized LanOutcome.NoWifi
            }
            delayedCancel?.invoke()
            delayedCancel = null
            backoffCancel?.invoke()
            backoffCancel = null
            if (onDone != null) pendingCallbacks.add(onDone)
            if (syncing) {
                rerunRequested = true
                return@synchronized null
            }
            syncing = true
            rerunRequested = false
            status = LanStatus.SYNCING
            null
        }

        if (immediateOutcome != null) {
            onStateChanged()
            onDone?.invoke(immediateOutcome)
            return
        }

        onStateChanged()
        executeAsync { runLoop() }
    }

    private fun runLoop() {
        while (true) {
            val outcome = runCatching { runSync() }.getOrElse { LanOutcome.PcOffline }
            val callbacks: List<(LanOutcome) -> Unit>? = synchronized(lock) {
                val again = rerunRequested && outcome is LanOutcome.Success
                rerunRequested = false
                if (again) {
                    null
                } else {
                    syncing = false
                    applyOutcomeLocked(outcome)
                    pendingCallbacks.toList().also { pendingCallbacks.clear() }
                }
            }
            if (callbacks == null) continue
            onStateChanged()
            callbacks.forEach { it(outcome) }
            return
        }
    }

    private fun applyOutcomeLocked(outcome: LanOutcome) {
        when (outcome) {
            is LanOutcome.Success -> {
                status = LanStatus.SYNCED
                backoffIndex = 0
                backoffCancel?.invoke()
                backoffCancel = null
                stopPassiveLocked()
            }
            LanOutcome.NoWifi -> {
                status = LanStatus.WAITING_HOME
                backoffIndex = 0
                backoffCancel?.invoke()
                backoffCancel = null
                stopPassiveLocked()
            }
            LanOutcome.Unpaired -> {
                status = if (isPaired()) LanStatus.UNPAIRED_BY_PC else LanStatus.UNPAIRED
                backoffIndex = 0
                cancelTimersLocked()
                stopPassiveLocked()
            }
            is LanOutcome.PinMismatch -> {
                status = LanStatus.PIN_MISMATCH
                backoffIndex = 0
                cancelTimersLocked()
                stopPassiveLocked()
            }
            LanOutcome.PcOffline, is LanOutcome.Failed -> {
                status = if (isPaired()) LanStatus.WAITING_HOME else LanStatus.UNPAIRED
                if (isPaired() && isWifiAvailable()) {
                    ensurePassiveLocked()
                    scheduleBackoffLocked()
                } else {
                    stopPassiveLocked()
                }
            }
        }
    }

    private fun ensurePassiveLocked() {
        if (passiveCancel != null) return
        passiveCancel = startPassiveDiscovery {
            synchronized(lock) {
                backoffIndex = 0
                backoffCancel?.invoke()
                backoffCancel = null
            }
            triggerAfter(500L)
        }
    }

    private fun stopPassiveLocked() {
        passiveCancel?.invoke()
        passiveCancel = null
    }

    private fun scheduleBackoffLocked() {
        backoffCancel?.invoke()
        backoffCancel = null
        if (backoffIndex >= backoffMs.size) return
        val delay = backoffMs[backoffIndex++]
        backoffCancel = scheduleDelayed(delay) {
            triggerNow(manual = false, onDone = null)
        }
    }

    private fun cancelTimersLocked() {
        delayedCancel?.invoke()
        delayedCancel = null
        backoffCancel?.invoke()
        backoffCancel = null
    }

    companion object {
        const val WIFI_DEBOUNCE_MS = 1500L
        val DEFAULT_BACKOFF_MS = longArrayOf(15_000L, 30_000L, 60_000L, 120_000L, 300_000L)
    }
}

/**
 * 手机端纯局域网直连调度入口（单后台线程，断网/不在家静默待命，绝不阻塞录音与出字）：
 * - 已配对时由常驻 `BallService` 启动 Wi-Fi 监听（`TRANSPORT_WIFI` + `NOT_VPN`，不要求外网）；
 * - 服务重启、配对完成、解除配对时自动恢复或注销监听；
 * - 不再依赖任何云同步开关、令牌、云端游标或域名。
 */
object SyncManager {
    private val worker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "valley-lan-sync").apply { isDaemon = true }
    }
    private val main = Handler(Looper.getMainLooper())
    private val watchLock = Any()

    @Volatile
    private var appContext: Context? = null

    private var wifiCallback: ConnectivityManager.NetworkCallback? = null
    private val activeWifis = LinkedHashSet<Network>()
    private val wifiIpv4 = HashMap<Network, String>()

    @Volatile
    private var coordinator: SyncCoordinator? = null

    val syncing: Boolean
        get() = coordinator?.syncing == true

    val status: LanStatus
        get() = coordinator?.status ?: LanStatus.UNPAIRED

    private fun ensureCoordinator(ctx: Context): SyncCoordinator {
        val app = ctx.applicationContext
        appContext = app
        coordinator?.let { return it }
        return synchronized(watchLock) {
            coordinator?.let { return@synchronized it }
            SyncCoordinator(
                isPaired = { Store(app).paired },
                isWifiAvailable = { LanClient.findWifiNetwork(app) != null },
                runSync = {
                    Core.ensureStoreSync(app)
                    LanClient.sync(app, Store(app)).also { if (it is LanOutcome.Success) { ClipSync.soon(app); Minutes.soon(app); Outbox.soon(app); PhoneLink.kick() } }
                },
                executeAsync = { block -> worker.execute(block) },
                scheduleDelayed = { delayMs, task ->
                    val r = Runnable { task() }
                    main.postDelayed(r, delayMs)
                    val cancel: () -> Unit = { main.removeCallbacks(r) }
                    cancel
                },
                startPassiveDiscovery = { onFound ->
                    val store = Store(app)
                    val wifi = LanClient.findWifiNetwork(app)
                    val pin = runCatching { JSONObject(store.lanPeer).optString("pin") }.getOrDefault("")
                    if (wifi != null && pin.isNotBlank()) {
                        LanDiscovery.startPassiveWatch(app, wifi, pin, onFound)
                    } else {
                        {}
                    }
                },
                onStateChanged = { Store(app).bumpSync() },
            ).also { coordinator = it }
        }
    }

    /** 由常驻 BallService 在启动及配对状态变更时调用：已配对则挂接 Wi-Fi 监听，未配对则注销。 */
    fun syncWatching(context: Context) {
        val app = context.applicationContext
        val store = Store(app)
        store.clearLegacyCloudPrefs()
        if (store.paired) {
            startWatching(app)
        } else {
            stopWatching(app)
            ensureCoordinator(app).onUnpaired()
        }
    }

    fun startWatching(context: Context) {
        val app = context.applicationContext
        val store = Store(app)
        store.clearLegacyCloudPrefs()
        if (!store.paired) return
        val coord = ensureCoordinator(app)
        synchronized(watchLock) {
            if (wifiCallback != null) return
            val cm = runCatching { app.getSystemService(ConnectivityManager::class.java) }.getOrNull() ?: return
            val request = NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .build()
            val cb = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    val isFirst = synchronized(watchLock) {
                        activeWifis.add(network)
                    }
                    if (isFirst) {
                        coord.onWifiAvailable(SyncCoordinator.WIFI_DEBOUNCE_MS)
                    }
                }

                override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
                    val v4 = linkProperties.linkAddresses
                        .mapNotNull { (it.address as? Inet4Address)?.hostAddress }
                        .sorted()
                        .joinToString(",")
                    if (v4.isEmpty()) return
                    val changed = synchronized(watchLock) {
                        activeWifis.add(network)
                        val prev = wifiIpv4.put(network, v4)
                        prev != v4
                    }
                    if (changed) {
                        coord.onWifiAvailable(SyncCoordinator.WIFI_DEBOUNCE_MS)
                    }
                }

                override fun onLost(network: Network) {
                    val noneLeft = synchronized(watchLock) {
                        activeWifis.remove(network)
                        wifiIpv4.remove(network)
                        activeWifis.isEmpty()
                    }
                    if (noneLeft) {
                        coord.onWifiLost()
                    }
                }
            }
            if (runCatching { cm.registerNetworkCallback(request, cb) }.isSuccess) {
                wifiCallback = cb
            }
        }
        // 服务刚重启时若已连着 Wi-Fi，延迟 1.5 秒温和补一次同步。
        if (LanClient.findWifiNetwork(app) != null) {
            coord.onWifiAvailable(SyncCoordinator.WIFI_DEBOUNCE_MS)
        }
    }

    fun stopWatching(context: Context) {
        val app = context.applicationContext
        val cb = synchronized(watchLock) {
            val old = wifiCallback
            wifiCallback = null
            activeWifis.clear()
            wifiIpv4.clear()
            old
        }
        if (cb != null) {
            runCatching {
                app.getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(cb)
            }
        }
        coordinator?.onWifiLost()
    }

    fun pair(context: Context, qr: JSONObject, done: (LanOutcome) -> Unit) {
        val app = context.applicationContext
        val coord = ensureCoordinator(app)
        worker.execute {
            val outcome = runCatching {
                Core.ensureStoreSync(app)
                LanClient.sync(app, Store(app), qr)
            }.getOrElse { LanOutcome.Failed(it.message ?: "配对失败") }
            if (outcome is LanOutcome.Success) {
                coord.onPaired()
                startWatching(app)
            }
            main.post { done(outcome) }
        }
    }

    fun unpair(context: Context) {
        val app = context.applicationContext
        val store = Store(app)
        store.lanPeer = ""
        store.lanLast = 0L
        stopWatching(app)
        ensureCoordinator(app).onUnpaired()
    }

    fun triggerAfter(context: Context, delayMs: Long = 2000L) {
        val app = context.applicationContext
        if (!Store(app).paired) return
        ensureCoordinator(app).triggerAfter(delayMs)
    }

    fun triggerNow(
        context: Context,
        manual: Boolean = false,
        onDone: ((LanOutcome) -> Unit)? = null,
    ) {
        val app = context.applicationContext
        val coord = ensureCoordinator(app)
        coord.triggerNow(manual = manual) { outcome ->
            if (onDone != null) main.post { onDone(outcome) }
        }
    }
}
