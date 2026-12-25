package local.valley.voice

import android.content.Context
import android.net.LinkProperties
import android.net.Network
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.security.MessageDigest
import java.util.Base64
import java.util.Collections
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * 局域网匿名发现（仅用于定位已配对电脑的新 IP，绝不替代证书指纹与凭据校验）：
 * - 发现标签由证书指纹 `SHA-256("valley-lan-discovery-v1:" || pinBytes)[0..16]` 派生，
 *   不含设备名、用户名或任何文本内容；旧版已配对手机直接复用已有 `pin` 即可生效。
 * - 主动发现：以物理 Wi-Fi 绑定的 UDP 38471 子网定向广播为主（100% 绕过 VPN），
 *   并行使用 API 33+ `NsdManager` 在同一 Wi-Fi `Network` 上发现 `_valley._tcp.` 作辅。
 * - 被动唤醒：手机先到家、电脑后开机时，在 Wi-Fi 下短暂挂接 `NsdManager` 捕捉电脑上线通告，
 *   同步成功或离开 Wi-Fi 立即释放。
 */
object LanDiscovery {
    const val PORT = 38471
    const val MDNS_SERVICE_TYPE = "_valley._tcp."
    private val PROBE_MAGIC = byteArrayOf('V'.code.toByte(), 'L'.code.toByte(), '1'.code.toByte(), '?'.code.toByte())
    private val REPLY_MAGIC = byteArrayOf('V'.code.toByte(), 'L'.code.toByte(), '1'.code.toByte(), '!'.code.toByte())
    private val ANNOUNCE_MAGIC = byteArrayOf('V'.code.toByte(), 'L'.code.toByte(), '1'.code.toByte(), '@'.code.toByte())
    private val TAG_PREFIX = "valley-lan-discovery-v1:".toByteArray(Charsets.UTF_8)

    /**
     * NsdManager 会在 `stopServiceDiscovery` / `unregisterServiceInfoCallback` 返回之后，
     * 继续在系统的 `ConnectivityThread` 上异步投递 `onDiscoveryStopped` / `onServiceInfoCallbackUnregistered` 等回调；
     * 若使用单次创建的 Executor 并在 finally 里 `shutdownNow()`，会直接在 `ConnectivityThread` 抛
     * `RejectedExecutionException` 杀掉整个进程（含 `BallService`）。
     * 因此统一复用进程级常驻守护线程且永不关闭。
     */
    private val nsdPool = Executors.newSingleThreadExecutor { r ->
        Thread(r, "valley-nsd").apply { isDaemon = true }
    }
    internal val nsdExecutor: Executor = Executor { command ->
        runCatching {
            nsdPool.execute { runCatching { command.run() } }
        }
    }

    fun discoveryTag(pinBytes: ByteArray): ByteArray {
        val md = MessageDigest.getInstance("SHA-256")
        md.update(TAG_PREFIX)
        md.update(pinBytes)
        return md.digest().copyOfRange(0, 16)
    }

    fun discoveryTagFromPin(pinBase64: String): ByteArray {
        val pinBytes = Base64.getDecoder().decode(pinBase64.trim())
        require(pinBytes.size == 32) { "无效证书指纹" }
        return discoveryTag(pinBytes)
    }

    fun tagHex8(tag: ByteArray): String {
        require(tag.size >= 8)
        return buildString(16) {
            for (i in 0 until 8) {
                append("%02x".format(tag[i].toInt() and 0xFF))
            }
        }
    }

    fun buildUdpProbe(tag: ByteArray): ByteArray {
        require(tag.size == 16)
        return ByteArray(20).apply {
            PROBE_MAGIC.copyInto(this, 0)
            tag.copyInto(this, 4)
        }
    }

    fun parseUdpReply(buf: ByteArray, len: Int, expectedTag: ByteArray): Int? {
        if (len != 22 || expectedTag.size != 16) return null
        val isReply = (0 until 4).all { buf[it] == REPLY_MAGIC[it] }
        val isAnnounce = (0 until 4).all { buf[it] == ANNOUNCE_MAGIC[it] }
        if (!isReply && !isAnnounce) return null
        val receivedTag = buf.copyOfRange(4, 20)
        if (!MessageDigest.isEqual(receivedTag, expectedTag)) return null
        val port = ((buf[20].toInt() and 0xFF) shl 8) or (buf[21].toInt() and 0xFF)
        return port.takeIf { it in 1..65535 }
    }

    /** 按本机 IPv4 与掩码长度计算当前子网定向广播地址（如 192.168.1.255）。 */
    fun directedBroadcast(ipBytes: ByteArray, prefixLen: Int): InetAddress? {
        if (ipBytes.size != 4 || prefixLen !in 1..30) return null
        val ip = ((ipBytes[0].toInt() and 0xFF) shl 24) or
            ((ipBytes[1].toInt() and 0xFF) shl 16) or
            ((ipBytes[2].toInt() and 0xFF) shl 8) or
            (ipBytes[3].toInt() and 0xFF)
        val mask = (-1) shl (32 - prefixLen)
        val bcast = ip or mask.inv()
        return InetAddress.getByAddress(
            byteArrayOf(
                (bcast ushr 24).toByte(),
                (bcast ushr 16).toByte(),
                (bcast ushr 8).toByte(),
                bcast.toByte(),
            ),
        )
    }

    /** 在指定物理 Wi-Fi 网络上同步执行一次有界主动发现（UDP 38471 + NSD 并行）。 */
    fun discoverOnWifi(
        ctx: Context,
        wifi: Network,
        linkProps: LinkProperties?,
        pinBase64: String,
        timeoutMs: Long = 2000L,
    ): List<InetAddress> {
        val tag = runCatching { discoveryTagFromPin(pinBase64) }.getOrNull() ?: return emptyList()
        val expectedName = "v-${tagHex8(tag)}"
        val routes = linkProps?.routes.orEmpty()
        val found = Collections.synchronizedSet(LinkedHashSet<String>())

        fun acceptAddress(addr: InetAddress?) {
            if (addr !is Inet4Address || !addr.isSiteLocalAddress) return
            if (routes.isNotEmpty() && routes.none { !it.hasGateway() && !it.isDefaultRoute && it.matches(addr) }) return
            val text = addr.hostAddress ?: return
            found.add(text)
        }

        // 1. 辅助通道：API 33+ NsdManager（显式绑定物理 Wi-Fi Network，复用常驻 nsdExecutor 防止异步停服回调崩溃）
        val nsd = runCatching { ctx.getSystemService(NsdManager::class.java) }.getOrNull()
        val closed = AtomicBoolean(false)
        val cbLock = Any()
        val activeCallbacks = ArrayList<() -> Unit>()
        var discoveryListener: NsdManager.DiscoveryListener? = null
        if (nsd != null) {
            val listener = object : NsdManager.DiscoveryListener {
                override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {}
                override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {}
                override fun onDiscoveryStarted(regType: String) {}
                override fun onDiscoveryStopped(serviceType: String) {}
                override fun onServiceLost(service: NsdServiceInfo) {}
                override fun onServiceFound(service: NsdServiceInfo) {
                    if (closed.get() || !service.serviceName.equals(expectedName, ignoreCase = true)) return
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                        val infoCb = object : NsdManager.ServiceInfoCallback {
                            override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {}
                            override fun onServiceLost() {}
                            override fun onServiceInfoCallbackUnregistered() {}
                            override fun onServiceUpdated(serviceInfo: NsdServiceInfo) {
                                if (!closed.get()) serviceInfo.hostAddresses.forEach(::acceptAddress)
                            }
                        }
                        if (runCatching { nsd.registerServiceInfoCallback(service, nsdExecutor, infoCb) }.isSuccess) {
                            val unregister: () -> Unit = {
                                runCatching { nsd.unregisterServiceInfoCallback(infoCb) }
                            }
                            val alreadyClosed = synchronized(cbLock) {
                                if (closed.get()) {
                                    true
                                } else {
                                    activeCallbacks.add(unregister)
                                    false
                                }
                            }
                            if (alreadyClosed) unregister()
                        }
                    } else {
                        @Suppress("DEPRECATION")
                        runCatching {
                            nsd.resolveService(
                                service,
                                nsdExecutor,
                                object : NsdManager.ResolveListener {
                                    override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {}
                                    override fun onServiceResolved(serviceInfo: NsdServiceInfo) {
                                        @Suppress("DEPRECATION")
                                        if (!closed.get()) acceptAddress(serviceInfo.host)
                                    }
                                },
                            )
                        }
                    }
                }
            }
            if (runCatching {
                    nsd.discoverServices(MDNS_SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, wifi, nsdExecutor, listener)
                }.isSuccess
            ) {
                discoveryListener = listener
            }
        }

        // 2. 主通道：UDP 38471 子网定向广播（wifi.bindSocket 100% 绕过 VPN）
        try {
            val probe = buildUdpProbe(tag)
            val targets = LinkedHashSet<InetAddress>()
            linkProps?.linkAddresses.orEmpty().forEach { la ->
                val a = la.address
                if (a is Inet4Address && a.isSiteLocalAddress) {
                    directedBroadcast(a.address, la.prefixLength)?.let { targets.add(it) }
                }
            }
            runCatching { targets.add(InetAddress.getByName("255.255.255.255")) }

            DatagramSocket().use { sock ->
                sock.broadcast = true
                runCatching { wifi.bindSocket(sock) }
                sock.soTimeout = 250

                fun sendProbes() {
                    for (dst in targets) {
                        runCatching {
                            sock.send(DatagramPacket(probe, probe.size, InetSocketAddress(dst, PORT)))
                        }
                    }
                }

                val deadline = System.currentTimeMillis() + timeoutMs
                var resent = false
                val start = System.currentTimeMillis()
                sendProbes()

                val buf = ByteArray(64)
                val packet = DatagramPacket(buf, buf.size)
                while (System.currentTimeMillis() < deadline) {
                    if (!resent && System.currentTimeMillis() - start >= 450L && found.isEmpty()) {
                        resent = true
                        sendProbes()
                    }
                    val ok = runCatching {
                        sock.receive(packet)
                        true
                    }.getOrDefault(false)
                    if (ok && parseUdpReply(packet.data, packet.length, tag) == PORT) {
                        acceptAddress(packet.address)
                    }
                    if (found.isNotEmpty() && System.currentTimeMillis() - start >= 260L) {
                        break
                    }
                }
            }
        } finally {
            val toUnregister = synchronized(cbLock) {
                closed.set(true)
                activeCallbacks.toList().also { activeCallbacks.clear() }
            }
            toUnregister.forEach { it() }
            discoveryListener?.let { l -> runCatching { nsd?.stopServiceDiscovery(l) } }
        }

        return synchronized(found) {
            found.mapNotNull { runCatching { InetAddress.getByName(it) }.getOrNull() }
        }
    }

    /**
     * 手机先到家、电脑后开机时的低功耗 mDNS 监听：
     * - 仅在已连上 Wi-Fi 且电脑暂未响应时开启，绑定物理 Wi-Fi Network；
     * - 匹配到本机配对电脑的匿名实例名 `v-<16hex>` 时回调 `onPcAppeared`；
     * - 同步成功或离开 Wi-Fi 时由调用方立即调用返回的 stop 函数释放。
     */
    fun startPassiveWatch(
        ctx: Context,
        wifi: Network,
        pinBase64: String,
        onPcAppeared: () -> Unit,
    ): () -> Unit {
        val tag = runCatching { discoveryTagFromPin(pinBase64) }.getOrNull() ?: return {}
        val expectedName = "v-${tagHex8(tag)}"
        val nsd = runCatching { ctx.getSystemService(NsdManager::class.java) }.getOrNull() ?: return {}
        val stopped = AtomicBoolean(false)
        val listener = object : NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
                stopped.set(true)
            }
            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {}
            override fun onDiscoveryStarted(regType: String) {}
            override fun onDiscoveryStopped(serviceType: String) {}
            override fun onServiceLost(service: NsdServiceInfo) {}
            override fun onServiceFound(service: NsdServiceInfo) {
                if (!stopped.get() && service.serviceName.equals(expectedName, ignoreCase = true)) {
                    onPcAppeared()
                }
            }
        }
        val started = runCatching {
            nsd.discoverServices(MDNS_SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, wifi, nsdExecutor, listener)
            true
        }.getOrDefault(false)
        if (!started) {
            stopped.set(true)
            return {}
        }
        return {
            if (stopped.compareAndSet(false, true)) {
                runCatching { nsd.stopServiceDiscovery(listener) }
            }
        }
    }
}
