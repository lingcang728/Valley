package local.valley.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.BeforeClass
import org.junit.Test
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.net.InetAddress
import java.nio.file.Files
import java.security.KeyStore
import java.security.MessageDigest
import java.util.Base64
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import javax.net.SocketFactory
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLSocket
import kotlin.concurrent.thread

/**
 * 覆盖纯局域网直连的 5 类核心自动验收场景：
 * 1. 直连失败后重新连上 Wi-Fi 自动去重触发；
 * 2. 无云同步配置/开关时直连照常全自动工作；
 * 3. 电脑换 IP 后经局域网发现仍能连上并记住新 IP；
 * 4. 传输中断后重试不丢不重；
 * 5. 假冒电脑（证书指纹不对）在握手阶段直接拒绝，绝不发送配对凭据或用户数据。
 */
class LanSyncTest {
    private data class CertFixture(
        val sslContext: SSLContext,
        val pinBase64: String,
    )

    private class FakeTimer {
        data class Scheduled(val delayMs: Long, val task: () -> Unit, var cancelled: Boolean = false)
        val tasks = ArrayList<Scheduled>()

        fun schedule(delayMs: Long, task: () -> Unit): () -> Unit {
            val s = Scheduled(delayMs, task)
            tasks.add(s)
            return { s.cancelled = true }
        }

        fun activeCount(): Int = tasks.count { !it.cancelled }

        fun runNextActive(): Long? {
            val idx = tasks.indexOfFirst { !it.cancelled }
            if (idx < 0) return null
            val item = tasks.removeAt(idx)
            item.task()
            return item.delayMs
        }
    }

    @Test
    fun wifiReconnectAfterDirectFailureTriggersSync() {
        val timer = FakeTimer()
        var wifiOn = false
        var pcOnline = false
        val attempts = AtomicInteger(0)
        var passiveStopped = false
        var passiveTrigger: (() -> Unit)? = null

        val coord = SyncCoordinator(
            isPaired = { true },
            isWifiAvailable = { wifiOn },
            runSync = {
                attempts.incrementAndGet()
                if (!wifiOn) LanOutcome.NoWifi
                else if (!pcOnline) LanOutcome.PcOffline
                else LanOutcome.Success(historyChanged = true, pending = 0L)
            },
            executeAsync = { it() },
            scheduleDelayed = timer::schedule,
            startPassiveDiscovery = { onFound ->
                passiveStopped = false
                passiveTrigger = onFound
                { passiveStopped = true }
            },
            onStateChanged = {},
        )

        // 1. 出门断 Wi-Fi 说话：进入 WAITING_HOME，不报错、不启动轮询
        coord.triggerNow(manual = false)
        assertEquals(LanStatus.WAITING_HOME, coord.status)
        assertEquals(0, attempts.get())
        assertEquals(0, timer.activeCount())

        // 2. 回家连上 Wi-Fi（电脑刚好已开）：去重延迟 1.5s 后自动同步成功
        wifiOn = true
        pcOnline = true
        coord.onWifiAvailable()
        coord.onWifiAvailable() // 连续回调应去重为 1 次
        assertEquals(1, timer.activeCount())
        assertEquals(SyncCoordinator.WIFI_DEBOUNCE_MS, timer.runNextActive())
        assertEquals(1, attempts.get())
        assertEquals(LanStatus.SYNCED, coord.status)
        assertEquals(0, timer.activeCount())

        // 3. 再次离家→先到家但电脑关机：进入指数退避 + 被动发现；离开 Wi-Fi 立刻全停
        pcOnline = false
        coord.onWifiLost()
        assertEquals(LanStatus.WAITING_HOME, coord.status)
        coord.onWifiAvailable()
        timer.runNextActive() // 首次尝试 PcOffline
        assertEquals(LanStatus.WAITING_HOME, coord.status)
        assertNotNull(passiveTrigger)
        assertFalse(passiveStopped)
        assertEquals(1, timer.activeCount())

        // 验证指数退避（15s → 30s），离开 Wi-Fi 立即停止退避与被动监听
        assertEquals(15_000L, timer.runNextActive())
        assertEquals(30_000L, timer.runNextActive())
        coord.onWifiLost()
        assertEquals(0, timer.activeCount())
        assertTrue(passiveStopped)

        // 4. 手机先到家、电脑后开机：被动发现收到电脑通告后 500ms 自动补传
        wifiOn = true
        coord.onWifiAvailable()
        timer.runNextActive() // 电脑还没开 -> 启动被动发现
        pcOnline = true
        passiveTrigger?.invoke()
        assertEquals(500L, timer.runNextActive())
        assertEquals(LanStatus.SYNCED, coord.status)
        assertTrue(passiveStopped)
        assertEquals(0, timer.activeCount())
    }

    @Test
    fun activeBackoffStopsAfterExhaustingScheduleWhilePassiveDiscoveryStillWakesSync() {
        val timer = FakeTimer()
        var pcOnline = false
        val attempts = AtomicInteger(0)
        var passiveStopped = false
        var passiveTrigger: (() -> Unit)? = null

        val coord = SyncCoordinator(
            isPaired = { true },
            isWifiAvailable = { true },
            runSync = {
                attempts.incrementAndGet()
                if (pcOnline) LanOutcome.Success(historyChanged = true) else LanOutcome.PcOffline
            },
            executeAsync = { it() },
            scheduleDelayed = timer::schedule,
            startPassiveDiscovery = { onFound ->
                passiveStopped = false
                passiveTrigger = onFound
                { passiveStopped = true }
            },
            onStateChanged = {},
        )

        coord.triggerNow(manual = false)
        assertEquals(1, attempts.get())
        // 完整走完 5 阶指数退避（15s→30s→1m→2m→5m）后停止主动定时轮询，不再每 5 分钟空转。
        val delays = SyncCoordinator.DEFAULT_BACKOFF_MS.map { timer.runNextActive() }
        assertEquals(SyncCoordinator.DEFAULT_BACKOFF_MS.toList(), delays)
        assertEquals(0, timer.activeCount())
        assertEquals(1 + SyncCoordinator.DEFAULT_BACKOFF_MS.size, attempts.get())
        assertFalse(passiveStopped)

        // 电脑稍后上线发通告：被动发现仍可在 500ms 内唤醒同步并收尾。
        pcOnline = true
        passiveTrigger?.invoke()
        assertEquals(500L, timer.runNextActive())
        assertEquals(LanStatus.SYNCED, coord.status)
        assertTrue(passiveStopped)
        assertEquals(0, timer.activeCount())
    }

    @Test
    fun directSyncWorksWithoutAnyCloudConfig() {
        // SyncCoordinator 构造和状态流转完全不依赖任何 syncEnabled / 令牌 / 云端游标
        val timer = FakeTimer()
        val synced = AtomicInteger(0)
        val coord = SyncCoordinator(
            isPaired = { true },
            isWifiAvailable = { true },
            runSync = {
                synced.incrementAndGet()
                LanOutcome.Success(historyChanged = true)
            },
            executeAsync = { it() },
            scheduleDelayed = timer::schedule,
            startPassiveDiscovery = { {} },
            onStateChanged = {},
        )
        coord.triggerAfter(2000L)
        assertEquals(2000L, timer.runNextActive())
        assertEquals(1, synced.get())
        assertEquals(LanStatus.SYNCED, coord.status)
    }

    @Test
    fun discoversNewComputerIpAndPersistsIt() {
        val peerSecret = "a".repeat(64)
        val realServer = startMockTlsServer(realCert, peerSecret)
        try {
            val savedHosts = mutableListOf("192.168.1.10") // 旧 IP 已失效
            val persisted = ArrayList<String>()

            // 模拟旧 IP 不可达 → 自动调用发现回调返回新 IP（loopback 模拟新地址）→ 真实 TLS 1.3 + 指纹校验通过
            val outcome = LanClient.syncWithFallback(
                cachedHosts = listOf(InetAddress.getByName("192.168.1.10")),
                discoverHosts = { listOf(InetAddress.getLoopbackAddress()) },
                connectHost = { host ->
                    if (host.hostAddress == "192.168.1.10") {
                        LanOutcome.PcOffline
                    } else {
                        LanClient.syncOverSocket(
                            socketFactory = SocketFactory.getDefault(),
                            host = host,
                            port = realServer.port,
                            pin = realCert.pinBase64,
                            credential = peerSecret,
                            isPairing = false,
                            offerFn = { LanClient.OfferResult("""{"rows":[],"want":[]}""", """{"covered":[]}""") },
                            finishFn = { _, _ -> LanClient.FinishResult(historyChanged = true, wordsChanged = false, pending = 0L) },
                        )
                    }
                },
                onNewHostConnected = { newIp ->
                    val merged = LanClient.mergePreferredHost(savedHosts, newIp)
                    savedHosts.clear()
                    savedHosts.addAll(merged)
                    persisted.add(newIp)
                },
            )

            assertTrue("expected Success, got $outcome", outcome is LanOutcome.Success)
            assertEquals(listOf("127.0.0.1"), persisted)
            assertEquals("127.0.0.1", savedHosts.first())
            assertEquals(listOf("127.0.0.1", "192.168.1.10"), savedHosts)
        } finally {
            realServer.close()
        }
    }

    @Test
    fun interruptedSocketTransferRetriesWithoutLossOrDuplicate() {
        val peerSecret = "b".repeat(64)
        val serverReceivedIds = CopyOnWriteArrayList<String>()
        val dropFirstReply = AtomicBoolean(true)
        val server = startMockTlsServer(realCert, peerSecret, dropFirstReply = dropFirstReply, receivedLog = serverReceivedIds)
        try {
            val phonePending = mutableSetOf("p-1", "p-2", "p-3")

            // 第 1 次：电脑收到数据后在发回回复前断线 → 手机绝不能清 pending
            val first = LanClient.syncOverSocket(
                socketFactory = SocketFactory.getDefault(),
                host = InetAddress.getLoopbackAddress(),
                port = server.port,
                pin = realCert.pinBase64,
                credential = peerSecret,
                isPairing = false,
                offerFn = {
                    LanClient.OfferResult(
                        deltaJson = """{"ids":${phonePending.joinToString(",", "[", "]") { "\"$it\"" }}}""",
                        ackJson = phonePending.joinToString(","),
                    )
                },
                finishFn = { _, ack ->
                    phonePending.removeAll(ack.split(",").toSet())
                    LanClient.FinishResult(historyChanged = true, wordsChanged = false, pending = phonePending.size.toLong())
                },
            )
            assertEquals(LanOutcome.PcOffline, first)
            assertEquals(3, phonePending.size) // 断线未确认，待传保持 3 条

            // 第 2 次：重试连接，电脑回传已有集合（跳过重复），手机收到回复并确认清理
            val second = LanClient.syncOverSocket(
                socketFactory = SocketFactory.getDefault(),
                host = InetAddress.getLoopbackAddress(),
                port = server.port,
                pin = realCert.pinBase64,
                credential = peerSecret,
                isPairing = false,
                offerFn = { manifest ->
                    val alreadyOnPc = Regex("""p-\d+""").findAll(manifest).map { it.value }.toSet()
                    val toSend = phonePending - alreadyOnPc
                    LanClient.OfferResult(
                        deltaJson = """{"ids":${toSend.joinToString(",", "[", "]") { "\"$it\"" }}}""",
                        ackJson = phonePending.joinToString(","),
                    )
                },
                finishFn = { _, ack ->
                    phonePending.removeAll(ack.split(",").toSet())
                    LanClient.FinishResult(historyChanged = false, wordsChanged = false, pending = phonePending.size.toLong())
                },
            )
            assertTrue("retry should succeed, got $second", second is LanOutcome.Success)
            assertEquals(0, phonePending.size)
            assertEquals(setOf("p-1", "p-2", "p-3"), serverReceivedIds.toSet())
            assertEquals(3, serverReceivedIds.size) // 无重复写入
        } finally {
            server.close()
        }
    }

    @Test
    fun fakeComputerWithWrongCertFingerprintIsRejectedBeforeSendingCredentials() {
        val peerSecret = "c".repeat(64)
        val attackerSawAppBytes = AtomicBoolean(false)
        val fakeServer = startMockTlsServer(fakeCert, peerSecret, sawAppBytes = attackerSawAppBytes)
        try {
            val outcome = LanClient.syncOverSocket(
                socketFactory = SocketFactory.getDefault(),
                host = InetAddress.getLoopbackAddress(),
                port = fakeServer.port,
                pin = realCert.pinBase64, // 手机只信任真电脑指纹
                credential = peerSecret,
                isPairing = false,
                offerFn = { error("must never reach offer on untrusted cert") },
                finishFn = { _, _ -> error("must never reach finish on untrusted cert") },
            )
            assertTrue("expected PinMismatch, got $outcome", outcome is LanOutcome.PinMismatch)
            assertFalse("attacker server must never receive peer secret or user data", attackerSawAppBytes.get())
        } finally {
            fakeServer.close()
        }
    }

    @Test
    fun explicitUnpairedFromRealPcStopsAutoRetry() {
        val server = startMockTlsServer(realCert, expectedPeer = "d".repeat(64))
        try {
            val outcome = LanClient.syncOverSocket(
                socketFactory = SocketFactory.getDefault(),
                host = InetAddress.getLoopbackAddress(),
                port = server.port,
                pin = realCert.pinBase64,
                credential = "e".repeat(64), // 旧凭据，电脑已解除配对
                isPairing = false,
                offerFn = { error("should stop on unpaired") },
                finishFn = { _, _ -> error("should stop on unpaired") },
            )
            assertEquals(LanOutcome.Unpaired, outcome)

            val timer = FakeTimer()
            val coord = SyncCoordinator(
                isPaired = { true },
                isWifiAvailable = { true },
                runSync = { LanOutcome.Unpaired },
                executeAsync = { it() },
                scheduleDelayed = timer::schedule,
                startPassiveDiscovery = { {} },
                onStateChanged = {},
            )
            coord.triggerNow(manual = false)
            assertEquals(LanStatus.UNPAIRED_BY_PC, coord.status)
            assertEquals(0, timer.activeCount())
            // 再连 Wi-Fi 也不会死循环重试，直到用户重新扫码
            coord.onWifiAvailable()
            assertEquals(0, timer.activeCount())
        } finally {
            server.close()
        }
    }

    @Test
    fun discoveryTagAndUdpProtocolValidateCorrectly() {
        val tag = LanDiscovery.discoveryTagFromPin(realCert.pinBase64)
        assertEquals(16, tag.size)
        assertEquals(16, LanDiscovery.tagHex8(tag).length)

        val probe = LanDiscovery.buildUdpProbe(tag)
        assertEquals(20, probe.size)
        assertEquals("VL1?", probe.copyOfRange(0, 4).decodeToString())

        val validReply = ByteArray(22).apply {
            "VL1!".toByteArray().copyInto(this, 0)
            tag.copyInto(this, 4)
            this[20] = (LanClient.PORT ushr 8).toByte()
            this[21] = (LanClient.PORT and 0xFF).toByte()
        }
        assertEquals(LanClient.PORT, LanDiscovery.parseUdpReply(validReply, 22, tag))

        val wrongTagReply = validReply.copyOf().also { it[19] = (it[19].toInt() xor 0xFF).toByte() }
        assertNull(LanDiscovery.parseUdpReply(wrongTagReply, 22, tag))

        val bcast24 = LanDiscovery.directedBroadcast(byteArrayOf(192.toByte(), 168.toByte(), 1, 42), 24)
        assertEquals("192.168.1.255", bcast24?.hostAddress)
        val bcast16 = LanDiscovery.directedBroadcast(byteArrayOf(10, 0, 5, 9), 16)
        assertEquals("10.0.255.255", bcast16?.hostAddress)
    }

    @Test
    fun nsdExecutorSurvivesExceptionsAndNeverRejectsLateCallbacks() {
        val latch = java.util.concurrent.CountDownLatch(1)
        // 即使某次回调抛异常，共享 nsdExecutor 也不应中断或拒绝后续异步到达的 onDiscoveryStopped 回调
        LanDiscovery.nsdExecutor.execute { error("simulated callback error") }
        LanDiscovery.nsdExecutor.execute { latch.countDown() }
        assertTrue("nsdExecutor should execute subsequent callbacks", latch.await(3, java.util.concurrent.TimeUnit.SECONDS))
    }

    // ------------------------------------------------------------------ 测试用真实 TLS 1.3 本地服务端

    private class MockServer(val port: Int, private val closeFn: () -> Unit) {
        fun close() = closeFn()
    }

    private fun startMockTlsServer(
        cert: CertFixture,
        expectedPeer: String,
        dropFirstReply: AtomicBoolean = AtomicBoolean(false),
        receivedLog: CopyOnWriteArrayList<String> = CopyOnWriteArrayList(),
        sawAppBytes: AtomicBoolean = AtomicBoolean(false),
    ): MockServer {
        val ss = cert.sslContext.serverSocketFactory.createServerSocket(0, 5, InetAddress.getLoopbackAddress()) as SSLServerSocket
        ss.enabledProtocols = arrayOf("TLSv1.3")
        val alive = AtomicBoolean(true)
        val t = thread(isDaemon = true, name = "mock-valley-tls") {
            while (alive.get()) {
                val client = runCatching { ss.accept() as SSLSocket }.getOrNull() ?: break
                runCatching {
                    client.use { sock ->
                        sock.soTimeout = 3000
                        sock.startHandshake()
                        val input = DataInputStream(sock.inputStream.buffered())
                        val output = DataOutputStream(sock.outputStream.buffered())
                        fun readFrame(): String {
                            val len = input.readInt()
                            sawAppBytes.set(true)
                            return ByteArray(len).also { input.readFully(it) }.decodeToString()
                        }
                        fun sendFrame(s: String) {
                            val b = s.encodeToByteArray()
                            output.writeInt(b.size)
                            output.write(b)
                            output.flush()
                        }
                        val hello = readFrame()
                        val peerMatch = Regex(""""peer"\s*:\s*"([a-f0-9]{64})"""").find(hello)?.groupValues?.get(1)
                        if (peerMatch != expectedPeer) {
                            sendFrame("""{"ok":false,"reason":"unpaired"}""")
                            return@use
                        }
                        sendFrame("""{"ok":true,"peer":""}""")
                        sendFrame("[" + receivedLog.joinToString(",") { "\"$it\"" } + "]")
                        val delta = readFrame()
                        Regex(""""(p-\d+)"""").findAll(delta).forEach { m ->
                            val id = m.groupValues[1]
                            if (id !in receivedLog) receivedLog.add(id)
                        }
                        if (dropFirstReply.compareAndSet(true, false)) {
                            // 模拟电脑已落盘后在回发 reply 前断线
                            return@use
                        }
                        sendFrame("""{"rows":[],"want":[]}""")
                        runCatching { readFrame() }
                    }
                }
            }
        }
        return MockServer(ss.localPort) {
            alive.set(false)
            runCatching { ss.close() }
            t.interrupt()
        }
    }

    companion object {
        private lateinit var realCert: CertFixture
        private lateinit var fakeCert: CertFixture

        @JvmStatic
        @BeforeClass
        fun initCerts() {
            realCert = createSelfSignedCert("valley-real")
            fakeCert = createSelfSignedCert("valley-fake")
        }

        private fun createSelfSignedCert(alias: String): CertFixture {
            val dir = Files.createTempDirectory("valley-tls-test").toFile()
            val p12 = File(dir, "$alias.p12")
            val pass = "testpass123"
            val keytool = File(System.getProperty("java.home"), "bin/keytool" + if (File.separatorChar == '\\') ".exe" else "")
            val proc = ProcessBuilder(
                keytool.absolutePath,
                "-genkeypair",
                "-alias", alias,
                "-keyalg", "EC",
                "-groupname", "secp256r1",
                "-sigalg", "SHA256withECDSA",
                "-dname", "CN=valley.local",
                "-validity", "7",
                "-storetype", "PKCS12",
                "-keystore", p12.absolutePath,
                "-storepass", pass,
                "-keypass", pass,
            ).redirectErrorStream(true).start()
            val out = proc.inputStream.bufferedReader().readText()
            assertEquals("keytool failed: $out", 0, proc.waitFor())

            val ks = KeyStore.getInstance("PKCS12").apply {
                p12.inputStream().use { load(it, pass.toCharArray()) }
            }
            val cert = ks.getCertificate(alias)
            val pin = Base64.getEncoder().encodeToString(MessageDigest.getInstance("SHA-256").digest(cert.encoded))
            val kmf = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm()).apply {
                init(ks, pass.toCharArray())
            }
            val ctx = SSLContext.getInstance("TLSv1.3").apply { init(kmf.keyManagers, null, null) }
            p12.delete()
            dir.delete()
            return CertFixture(ctx, pin)
        }
    }
}
