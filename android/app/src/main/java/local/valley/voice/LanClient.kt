package local.valley.voice

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import org.json.JSONArray
import org.json.JSONObject
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.Base64
import javax.net.SocketFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLException
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509TrustManager

/** 单次局域网直连结果分类（把「不在家/电脑未开」与「配对失效/假冒电脑」严格区分）。 */
sealed class LanOutcome {
    data class Success(
        val historyChanged: Boolean = false,
        val wordsChanged: Boolean = false,
        val pending: Long = 0L,
        val connectedHost: String = "",
        val newPeerSecret: String = "",
    ) : LanOutcome()

    object NoWifi : LanOutcome()
    object PcOffline : LanOutcome()
    object Unpaired : LanOutcome()
    data class PinMismatch(val message: String = "电脑身份不匹配") : LanOutcome()
    data class Failed(val message: String) : LanOutcome()
}

data class AsrReply(
    val ok: Boolean,
    val text: String = "",
    val ms: Long = 0L,
    val gainDb: Float = 0f,
    val empty: Boolean = true,
    val reason: String = "",
)

/** 配对和日常直连共用一条固定证书的 TLS 1.3 通道；先试记住的 IP，失败再走匿名局域网发现并记住新 IP。 */
object LanClient {
    private const val MAX = 24 * 1024 * 1024
    const val PORT = 38471

    private val IPV4_RE = Regex("""[0-9]{1,3}(\.[0-9]{1,3}){3}""")
    private val HEX32_RE = Regex("[a-f0-9]{32}")
    private val HEX64_RE = Regex("[a-f0-9]{64}")
    private val WELCOME_OK_RE = Regex(""""ok"\s*:\s*(true|false)""")
    private val WELCOME_PEER_RE = Regex(""""peer"\s*:\s*"([a-f0-9]{64})"""")
    private val WELCOME_REASON_RE = Regex(""""reason"\s*:\s*"([a-z_]+)"""")

    private fun address(host: String): InetAddress {
        require(host.matches(IPV4_RE))
        return InetAddress.getByName(host).also { require(it is Inet4Address && it.isSiteLocalAddress) }
    }

    fun validate(raw: String): JSONObject {
        require(raw.length <= 1024)
        val qr = JSONObject(raw)
        require(qr.getInt("valley") == 1 && qr.getString("ticket").matches(HEX32_RE))
        require(Base64.getDecoder().decode(qr.getString("pin")).size == 32)
        val hosts = qr.getJSONArray("hosts")
        require(hosts.length() in 1..5)
        repeat(hosts.length()) { address(hosts.getString(it)) }
        return qr
    }

    fun pinnedTls(pin: String): SSLContext {
        val expected = Base64.getDecoder().decode(pin.trim())
        require(expected.size == 32) { "无效证书指纹" }
        val trust = object : X509TrustManager {
            override fun getAcceptedIssuers() = emptyArray<X509Certificate>()
            override fun checkClientTrusted(chain: Array<X509Certificate>, auth: String) {
                throw CertificateException()
            }

            override fun checkServerTrusted(chain: Array<X509Certificate>, auth: String) {
                val leaf = chain.firstOrNull() ?: throw CertificateException()
                leaf.checkValidity()
                if (!MessageDigest.isEqual(expected, MessageDigest.getInstance("SHA-256").digest(leaf.encoded))) {
                    throw CertificateException("电脑身份不匹配")
                }
            }
        }
        return SSLContext.getInstance("TLSv1.3").apply { init(null, arrayOf(trust), null) }
    }

    /** 将最新连上的 IP 放到首位并去重（最多保留 5 个），下次直接秒连。 */
    fun mergePreferredHost(existing: List<String>, connected: String): List<String> {
        val out = LinkedHashSet<String>()
        if (connected.isNotBlank()) out.add(connected)
        existing.forEach { if (it.isNotBlank()) out.add(it) }
        return out.take(5)
    }

    data class OfferResult(val deltaJson: String, val ackJson: String)
    data class FinishResult(val historyChanged: Boolean, val wordsChanged: Boolean, val pending: Long)

    internal fun parseWelcome(raw: String): Triple<Boolean, String, String> {
        val ok = WELCOME_OK_RE.find(raw)?.groupValues?.get(1) == "true"
        val peer = WELCOME_PEER_RE.find(raw)?.groupValues?.get(1).orEmpty()
        val reason = WELCOME_REASON_RE.find(raw)?.groupValues?.get(1).orEmpty()
        return Triple(ok, peer, reason)
    }

    /**
     * 纯 Socket + TLS 1.3 直连协议执行器（不依赖 Android 框架，可直接用于 JVM 单元测试）：
     * - 校验服务器叶子证书 SHA-256 指纹与 `pin` 一致后才发送配对凭据和业务数据；
     * - 区分连不上（PcOffline）、证书指纹不对（PinMismatch）、电脑解除配对（Unpaired）。
     */
    fun syncOverSocket(
        socketFactory: SocketFactory,
        host: InetAddress,
        port: Int,
        pin: String,
        credential: String,
        isPairing: Boolean,
        connectTimeoutMs: Int = 650,
        readTimeoutMs: Int = 6500,
        offerFn: (manifestJson: String) -> OfferResult,
        finishFn: (replyJson: String, ackJson: String) -> FinishResult,
    ): LanOutcome {
        val tls = runCatching { pinnedTls(pin) }.getOrElse {
            return LanOutcome.Failed("配对凭据无效")
        }
        val raw: Socket = socketFactory.createSocket()
        raw.use {
            if (runCatching { raw.connect(InetSocketAddress(host, port), connectTimeoutMs) }.isFailure) {
                return LanOutcome.PcOffline
            }
            raw.soTimeout = readTimeoutMs
            raw.tcpNoDelay = true
            val ssl = try {
                (tls.socketFactory.createSocket(raw, host.hostAddress, port, true) as SSLSocket).apply {
                    enabledProtocols = arrayOf("TLSv1.3")
                    startHandshake()
                }
            } catch (e: SSLException) {
                return if (hasCertificateFailure(e)) LanOutcome.PinMismatch() else LanOutcome.PcOffline
            } catch (e: Exception) {
                return if (hasCertificateFailure(e)) LanOutcome.PinMismatch() else LanOutcome.PcOffline
            }
            ssl.use { socket ->
                return try {
                    val input = DataInputStream(socket.inputStream.buffered())
                    val output = DataOutputStream(socket.outputStream.buffered())
                    fun read(): String {
                        val length = input.readInt()
                        require(length in 1..MAX)
                        return ByteArray(length).also { input.readFully(it) }.decodeToString()
                    }
                    fun send(data: String) {
                        val bytes = data.encodeToByteArray()
                        require(bytes.size in 1..MAX)
                        output.writeInt(bytes.size)
                        output.write(bytes)
                        output.flush()
                    }
                    val key = if (isPairing) "ticket" else "peer"
                    send("""{"$key":"$credential"}""")
                    val (ok, newPeer, reason) = parseWelcome(read())
                    if (!ok) {
                        return when (reason) {
                            "unpaired" -> LanOutcome.Unpaired
                            "expired" -> LanOutcome.Failed("配对码已失效，请重新生成")
                            else -> if (isPairing) LanOutcome.Failed("配对失败，请重新生成配对码") else LanOutcome.Unpaired
                        }
                    }
                    if (isPairing && !newPeer.matches(HEX64_RE)) {
                        return LanOutcome.Failed("电脑返回的配对凭据无效")
                    }
                    val manifest = read()
                    val offered = offerFn(manifest)
                    send(offered.deltaJson)
                    val reply = read()
                    val finished = finishFn(reply, offered.ackJson)
                    runCatching { send("true") }
                    LanOutcome.Success(
                        historyChanged = finished.historyChanged,
                        wordsChanged = finished.wordsChanged,
                        pending = finished.pending,
                        connectedHost = host.hostAddress.orEmpty(),
                        newPeerSecret = newPeer,
                    )
                } catch (e: SSLException) {
                    if (hasCertificateFailure(e)) LanOutcome.PinMismatch() else LanOutcome.PcOffline
                } catch (_: Exception) {
                    LanOutcome.PcOffline
                }
            }
        }
    }

    /** 180ms 极速探活：只做 TLS 握手 + 配对凭据校验，不发任何音频。 */
    fun probeOverSocket(
        socketFactory: SocketFactory,
        host: InetAddress,
        port: Int,
        pin: String,
        credential: String,
        connectTimeoutMs: Int = 180,
        readTimeoutMs: Int = 700,
    ): Boolean {
        val tls = runCatching { pinnedTls(pin) }.getOrNull() ?: return false
        val raw: Socket = socketFactory.createSocket()
        return raw.use {
            if (runCatching { raw.connect(InetSocketAddress(host, port), connectTimeoutMs) }.isFailure) return false
            raw.soTimeout = readTimeoutMs
            raw.tcpNoDelay = true
            val ssl = try {
                (tls.socketFactory.createSocket(raw, host.hostAddress, port, true) as SSLSocket).apply {
                    enabledProtocols = arrayOf("TLSv1.3")
                    startHandshake()
                }
            } catch (_: Exception) {
                return false
            }
            ssl.use { socket ->
                try {
                    val input = DataInputStream(socket.inputStream.buffered())
                    val output = DataOutputStream(socket.outputStream.buffered())
                    val bytes = """{"peer":"$credential","op":"probe"}""".encodeToByteArray()
                    output.writeInt(bytes.size)
                    output.write(bytes)
                    output.flush()
                    val n = input.readInt()
                    require(n in 1..65536)
                    val rawJson = ByteArray(n).also { input.readFully(it) }.decodeToString()
                    parseWelcome(rawJson).first
                } catch (_: Exception) {
                    false
                }
            }
        }
    }

    /** 单段远程识别：Hello(op=asr) → 请求头 JSON → N*2 字节 i16 小端 PCM → 回复 JSON。 */
    fun asrOverSocket(
        socketFactory: SocketFactory,
        host: InetAddress,
        port: Int,
        pin: String,
        credential: String,
        samples: ShortArray,
        live: Boolean,
        connectTimeoutMs: Int = 180,
        readTimeoutMs: Int = 2500,
    ): AsrReply {
        val started = System.nanoTime()
        fun elapsed() = (System.nanoTime() - started) / 1_000_000
        val tls = runCatching { pinnedTls(pin) }.getOrElse {
            return AsrReply(ok = false, reason = "pin")
        }
        val raw: Socket = socketFactory.createSocket()
        return raw.use {
            if (runCatching { raw.connect(InetSocketAddress(host, port), connectTimeoutMs) }.isFailure) {
                return AsrReply(ok = false, reason = "offline")
            }
            val connected = elapsed()
            // 握手和认证不等待模型推理。只有送完音频后才启用完整识别超时。
            val helloTimeout = minOf(readTimeoutMs, 700)
            raw.soTimeout = helloTimeout
            raw.tcpNoDelay = true
            val ssl = try {
                (tls.socketFactory.createSocket(raw, host.hostAddress, port, true) as SSLSocket).apply {
                    enabledProtocols = arrayOf("TLSv1.3")
                    soTimeout = helloTimeout
                    startHandshake()
                }
            } catch (e: Exception) {
                return AsrReply(ok = false, reason = if (hasCertificateFailure(e)) "pin" else "offline")
            }
            val handshake = elapsed()
            ssl.use { socket ->
                try {
                    val input = DataInputStream(socket.inputStream.buffered())
                    val output = DataOutputStream(socket.outputStream.buffered())
                    fun sendFrame(text: String) {
                        val bytes = text.encodeToByteArray()
                        output.writeInt(bytes.size)
                        output.write(bytes)
                        output.flush()
                    }
                    fun readFrame(): JSONObject {
                        val n = input.readInt()
                        require(n in 1..1048576)
                        val text = ByteArray(n).also { input.readFully(it) }.decodeToString()
                        return JSONObject(text)
                    }
                    sendFrame("""{"peer":"$credential","op":"asr"}""")
                    val welcome = readFrame()
                    val accepted = elapsed()
                    if (!welcome.optBoolean("ok")) {
                        return AsrReply(ok = false, reason = welcome.optString("reason").ifEmpty { "unpaired" })
                    }
                    sendFrame("""{"rate":16000,"samples":${samples.size},"live":$live}""")
                    val bytes = ByteArray(samples.size * 2)
                    for (i in samples.indices) {
                        val v = samples[i].toInt()
                        bytes[i * 2] = (v and 0xFF).toByte()
                        bytes[i * 2 + 1] = ((v shr 8) and 0xFF).toByte()
                    }
                    output.write(bytes)
                    output.flush()
                    val sent = elapsed()
                    socket.soTimeout = readTimeoutMs
                    val reply = readFrame()
                    android.util.Log.i("Valley", "LAN_ASR connect=$connected tls=" + (handshake-connected) +
                        " hello=" + (accepted-handshake) + " upload=" + (sent-accepted) +
                        " response=" + (elapsed()-sent) + " server=" + reply.optLong("ms"))
                    if (!reply.optBoolean("ok")) {
                        return AsrReply(ok = false, reason = reply.optString("reason"))
                    }
                    AsrReply(
                        ok = true,
                        text = reply.optString("text"),
                        ms = reply.optLong("ms"),
                        gainDb = reply.optDouble("gain_db", 0.0).toFloat(),
                        empty = reply.optBoolean("empty"),
                    )
                } catch (e: Exception) {
                    AsrReply(ok = false, reason = if (hasCertificateFailure(e)) "pin" else "offline")
                }
            }
        }
    }

    /**
     * 依次尝试已知候选 IP，失败后执行发现回调再试新地址（便于 JVM 单测直接覆盖「换 IP 后自动连上」与「假冒电脑拒绝」）。
     */
    fun syncWithFallback(
        cachedHosts: List<InetAddress>,
        discoverHosts: () -> List<InetAddress>,
        connectHost: (InetAddress) -> LanOutcome,
        onNewHostConnected: (String) -> Unit,
    ): LanOutcome {
        val tried = LinkedHashSet<String>()
        var sawPinMismatch = false

        fun tryList(list: List<InetAddress>, fromDiscovery: Boolean): LanOutcome? {
            for (host in list) {
                val ip = host.hostAddress ?: continue
                if (!tried.add(ip)) continue
                when (val r = connectHost(host)) {
                    is LanOutcome.Success -> {
                        if (fromDiscovery || (cachedHosts.firstOrNull()?.hostAddress != ip)) {
                            onNewHostConnected(ip)
                        }
                        return r
                    }
                    is LanOutcome.Unpaired -> return r
                    is LanOutcome.PinMismatch -> sawPinMismatch = true
                    is LanOutcome.Failed -> return r
                    LanOutcome.NoWifi -> return r
                    LanOutcome.PcOffline -> Unit
                }
            }
            return null
        }

        tryList(cachedHosts, fromDiscovery = false)?.let { return it }
        val discovered = runCatching { discoverHosts() }.getOrDefault(emptyList())
        tryList(discovered, fromDiscovery = true)?.let { return it }
        return if (sawPinMismatch) LanOutcome.PinMismatch() else LanOutcome.PcOffline
    }

    private fun hasCertificateFailure(t: Throwable?): Boolean {
        var cur = t
        while (cur != null) {
            if (cur is CertificateException) return true
            val msg = cur.message.orEmpty()
            if (msg.contains("Certificate", ignoreCase = true) || msg.contains("电脑身份")) return true
            cur = cur.cause
        }
        return false
    }

    /** 找到当前物理 Wi-Fi 网络（显式排除 VPN，不要求能上外网）。 */
    fun findWifiNetwork(ctx: Context): Network? {
        val cm = ctx.getSystemService(ConnectivityManager::class.java) ?: return null
        return cm.allNetworks.firstOrNull { net ->
            val caps = cm.getNetworkCapabilities(net)
            caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true &&
                caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
        }
    }

    fun sync(ctx: Context, store: Store, qr: JSONObject? = null): LanOutcome {
        val rawPeer = if (qr != null) null else store.lanPeer
        if (qr == null && rawPeer.isNullOrBlank()) return LanOutcome.Unpaired
        val target = qr ?: runCatching { JSONObject(rawPeer!!) }.getOrElse { return LanOutcome.Unpaired }

        val wifi = findWifiNetwork(ctx) ?: return LanOutcome.NoWifi
        val cm = ctx.getSystemService(ConnectivityManager::class.java)
        val linkProps = runCatching { cm.getLinkProperties(wifi) }.getOrNull()
        val routes = linkProps?.routes.orEmpty()
        val pin = target.optString("pin")
        val credential = if (qr != null) target.optString("ticket") else target.optString("peer")
        if (pin.isBlank() || credential.isBlank()) return LanOutcome.Unpaired

        val hostsArr = target.optJSONArray("hosts") ?: JSONArray()
        val savedHostStrings = List(hostsArr.length()) { hostsArr.optString(it) }.filter { it.isNotBlank() }
        val cachedAddresses = savedHostStrings
            .mapNotNull { runCatching { address(it) }.getOrNull() }
            .filter { host -> routes.isEmpty() || routes.any { !it.hasGateway() && !it.isDefaultRoute && it.matches(host) } }

        val outcome = syncWithFallback(
            cachedHosts = cachedAddresses,
            discoverHosts = {
                if (qr != null) emptyList()
                else LanDiscovery.discoverOnWifi(ctx, wifi, linkProps, pin)
            },
            connectHost = { host ->
                syncOverSocket(
                    socketFactory = wifi.socketFactory,
                    host = host,
                    port = PORT,
                    pin = pin,
                    credential = credential,
                    isPairing = qr != null,
                    offerFn = { manifest ->
                        val raw = Core.lanOffer(manifest)
                        val obj = JSONObject(raw)
                        check(obj.optString("error").isEmpty()) { obj.optString("error") }
                        OfferResult(
                            deltaJson = obj.getJSONObject("delta").toString(),
                            ackJson = obj.getJSONObject("ack").toString(),
                        )
                    },
                    finishFn = { reply, ack ->
                        val raw = Core.lanFinish(reply, ack)
                        val obj = JSONObject(raw)
                        check(obj.optString("error").isEmpty()) { obj.optString("error") }
                        FinishResult(
                            historyChanged = obj.optBoolean("history_changed"),
                            wordsChanged = obj.optBoolean("words_changed"),
                            pending = obj.optLong("pending", 0L),
                        )
                    },
                )
            },
            onNewHostConnected = { newIp ->
                if (qr == null) {
                    val updated = mergePreferredHost(savedHostStrings, newIp)
                    target.put("hosts", JSONArray(updated))
                    store.lanPeer = target.toString()
                }
            },
        )

        if (outcome is LanOutcome.Success) {
            if (qr != null) {
                val updated = mergePreferredHost(savedHostStrings, outcome.connectedHost)
                target.remove("ticket")
                target.put("hosts", JSONArray(updated))
                target.put("peer", outcome.newPeerSecret)
                store.lanPeer = target.toString()
            }
            store.lanLast = System.currentTimeMillis()
            if (outcome.historyChanged) {
                store.bumpHistory()
                Recordings.prune(ctx)
            }
            if (outcome.wordsChanged) store.bumpWords()
            store.bumpSync()
        }
        return outcome
    }
}
