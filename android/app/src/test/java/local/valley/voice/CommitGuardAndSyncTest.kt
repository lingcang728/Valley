package local.valley.voice

import kotlinx.coroutines.test.runTest
import local.valley.voice.asr.DimensityBenchmarkRunner
import local.valley.voice.asr.ModelArtifactDownloader
import local.valley.voice.asr.ModelRegistry
import local.valley.voice.asr.PinnedModelManifest
import local.valley.voice.audio.AudioChunkPipeline
import local.valley.voice.polish.DeepSeekPolishClient
import local.valley.voice.safety.CommitDecision
import local.valley.voice.safety.CommitGuard
import local.valley.voice.safety.FallbackReason
import local.valley.voice.safety.FocusAnchor
import local.valley.voice.sync.AllowlistedHistoryPayload
import local.valley.voice.sync.DictationMode
import local.valley.voice.sync.EnvelopeCrypto
import local.valley.voice.sync.PairingCrypto
import local.valley.voice.sync.SyncStateReducer
import local.valley.voice.text.EffectiveAliasEntry
import local.valley.voice.text.EffectiveDictionarySnapshot
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import javax.crypto.AEADBadTagException

class CommitGuardAndSyncTest {

    private fun baseAnchor() = FocusAnchor(
        windowId = 42,
        packageName = "com.tencent.mm",
        nodeKey = "chat_input#EditText#1",
        selectionStart = 10,
        selectionEnd = 10,
        isEditable = true,
        isPasswordOrSensitive = false,
        hasImeComposing = false,
        imeConnectionAvailable = true,
    )

    @Test
    fun allowsSingleCommitWhenAllThreePhasesMatch() {
        val a = baseAnchor()
        val decision = CommitGuard.evaluate("s1", "你好山谷", false, true, a, a, a)
        assertTrue(decision is CommitDecision.AllowCommitOnce)
    }

    @Test
    fun fallsBackToManualCopyWhenXiaobuComposingOrWindowChanges() {
        val a = baseAnchor()
        val composing = a.copy(hasImeComposing = true)
        val d1 = CommitGuard.evaluate("s2", "你好", false, true, a, a, composing)
        assertEquals(FallbackReason.IME_COMPOSING, (d1 as CommitDecision.FallbackManualCopy).reason)

        val switched = a.copy(windowId = 99)
        val d2 = CommitGuard.evaluate("s3", "你好", false, true, a, switched, switched)
        assertEquals(FallbackReason.WINDOW_CHANGED, (d2 as CommitDecision.FallbackManualCopy).reason)
    }

    @Test
    fun audioPipelineDoesNotAdvanceCursorOnDecodeFailure() {
        val pipe = AudioChunkPipeline(sampleRateHz = 1000, chunkDurationMs = 1000, overlapDurationMs = 200)
        val loud = ShortArray(1000) { 6000 }
        pipe.appendPcm(loud)
        val chunk1 = pipe.nextPendingChunk(flush = false)!!
        assertEquals(0, chunk1.startFrame)
        assertEquals(1000, chunk1.endFrame)
        assertFalse(chunk1.overlapped)
        assertEquals(0, pipe.health().decodedCursorFrames)
        val retry = pipe.nextPendingChunk(flush = false)!!
        assertEquals(0, retry.startFrame)
        pipe.markChunkDecoded(retry.endFrame)
        assertEquals(1000, pipe.health().decodedCursorFrames)
    }

    @Test
    fun syncReducerNeverResurrectsDeletedRecordAndAppliesVersionedEffectiveDictionary() {
        val reducer = SyncStateReducer()
        reducer.commitPullPage(40)
        reducer.applyRemoteTombstone("rec-1")
        reducer.applyRemoteHistoryPut(
            AllowlistedHistoryPayload("rec-1", "旧内容", 1000L, DictationMode.FAITHFUL, "pc-1")
        )
        assertTrue(reducer.records().isEmpty())
        assertEquals(40L, reducer.cursorState.pullCursor)

        reducer.applyEffectiveDictionary(
            EffectiveDictionarySnapshot(2L, 2000L, listOf(EffectiveAliasEntry("GitHub", listOf("git hub"))))
        )
        // 旧版本不得覆盖新版本
        reducer.applyEffectiveDictionary(
            EffectiveDictionarySnapshot(1L, 1000L, emptyList())
        )
        assertEquals(2L, reducer.dictionarySnapshot.version)
        assertEquals(1, reducer.dictionarySnapshot.entries.size)
    }

    @Test
    fun modelDownloaderRejectsUnpinnedHashAndVerifiesExactSha256() = runTest {
        val tmpDir = File(System.getProperty("java.io.tmpdir"), "valley-model-test-${System.nanoTime()}")
        tmpDir.mkdirs()
        try {
            val downloader = ModelArtifactDownloader(tmpDir)
            assertFalse(ModelArtifactDownloader.isValidPinnedSha256(ModelRegistry.COHERE_NANO_Q8_BASELINE.sha256))

            val payload = "cohere-nano-q8-fixture".toByteArray()
            val expectedHash = ModelArtifactDownloader.computeSha256Hex(payload)
            val pinned = PinnedModelManifest(
                id = "test-nano",
                displayName = "Test Nano",
                quantization = "Q8_0",
                sha256 = expectedHash,
                tokenizerVersion = "bpe-1",
                runtimeBackend = "arm64",
                executionTarget = "cpu",
            )
            downloader.targetFile(pinned).writeBytes(payload)
            assertTrue(downloader.verifyInstalled(pinned))

            // 篡改一个字节后校验必须失败
            downloader.targetFile(pinned).writeBytes(payload + byteArrayOf(0x01))
            assertFalse(downloader.verifyInstalled(pinned))
        } finally {
            tmpDir.deleteRecursively()
        }
    }

    @Test
    fun deepSeekPolishFallsBackSilentlyToFaithfulTextWithBriefNote() = runTest {
        var networkCalls = 0
        val client = DeepSeekPolishClient(
            httpInvoker = { _, _ ->
                networkCalls += 1
                error("should not be called when offline or unconfigured")
            }
        )

        val offline = client.polishOrFallback(
            faithfulText = "周五发，先别合并。",
            mode = DictationMode.DEEP,
            apiKeyProvider = { "sk-test" },
            isOffline = true,
        )
        assertFalse(offline.usedPolish)
        assertEquals("周五发，先别合并。", offline.text)
        assertNotNull(offline.briefNote)
        assertEquals(0, networkCalls)

        val noKey = client.polishOrFallback(
            faithfulText = "周五发，先别合并。",
            mode = DictationMode.DEEP,
            apiKeyProvider = { null },
            isOffline = false,
        )
        assertFalse(noKey.usedPolish)
        assertEquals("周五发，先别合并。", noKey.text)
        assertNotNull(noKey.briefNote)
        assertEquals(0, networkCalls)
    }

    @Test
    fun envelopeCryptoRoundTripsAndRejectsTamperedAad() {
        val key = ByteArray(32) { it.toByte() }
        val plaintext = """{"text":"山谷离线听写"}""".toByteArray()
        val aad = "op-1:history_put:1".toByteArray()
        val sealed = EnvelopeCrypto.seal(key, plaintext, aad)
        val opened = EnvelopeCrypto.open(key, sealed.nonce, sealed.ciphertext, aad)
        assertArrayEquals(plaintext, opened)

        var badTagCaught = false
        try {
            EnvelopeCrypto.open(key, sealed.nonce, sealed.ciphertext, "tampered".toByteArray())
        } catch (_: AEADBadTagException) {
            badTagCaught = true
        }
        assertTrue(badTagCaught)
    }

    @Test
    fun pairingCryptoRoundTripsP256EcdhAndRejectsWrongPairingToken() {
        val phonePair = PairingCrypto.generateEphemeralP256KeyPair()
        val phonePubSpki = PairingCrypto.exportPublicKeySpkiB64(phonePair)
        val cek = ByteArray(32) { (it * 7 + 3).toByte() }
        val pairingToken = "pair_findx9_session_01"

        val bundleB64 = PairingCrypto.wrapCekForTarget(cek, phonePubSpki, pairingToken)
        val unwrapped = PairingCrypto.unwrapCek(bundleB64, phonePair, pairingToken)
        assertArrayEquals(cek, unwrapped)

        var badSessionCaught = false
        try {
            PairingCrypto.unwrapCek(bundleB64, phonePair, "pair_other_session")
        } catch (_: AEADBadTagException) {
            badSessionCaught = true
        }
        assertTrue(badSessionCaught)
    }

    @Test
    fun dimensityBenchmarkComputesP50P95PeakMemoryAndThermalThrottling() = runTest {
        val report = DimensityBenchmarkRunner.summarize(
            deviceModel = "OPPO Find X9 (PLJ110)",
            executionTarget = "Dimensity-9500-ARM64-CPU",
            modelId = ModelRegistry.COHERE_NANO_Q8_BASELINE.id,
            coldStartMs = 980L,
            consecutiveRunsMs = listOf(400L, 400L, 400L, 420L, 450L, 480L, 500L, 520L, 540L, 560L),
            peakRssKb = 512L * 1024L,
        )
        assertEquals(980L, report.coldStartMs)
        assertEquals(450L, report.p50ReleaseToReadyMs)
        assertEquals(560L, report.p95ReleaseToReadyMs)
        assertEquals(512.0, report.peakRssMb, 0.01)
        assertEquals(400L, report.earlyAvgMs)
        assertEquals(540L, report.lateAvgMs)
        assertEquals(1.35, report.thermalDriftRatio, 0.01)
        assertTrue(report.thermalThrottled)

        // 验证 runTenRoundBaseline 使用确定性时钟准确采集冷启动与 10 轮耗时
        var clockMs = 0L
        val stepped = DimensityBenchmarkRunner.runTenRoundBaseline(
            samplePcm16 = ShortArray(1600),
            rounds = 10,
            initBlock = { clockMs += 1050L },
            decodeOnce = { _, idx ->
                clockMs += 410L + idx * 5L
                Result.success("ok-$idx")
            },
            samplePeakRssKb = { 640L * 1024L },
            nowNanos = { clockMs * 1_000_000L },
        )
        assertEquals(1050L, stepped.coldStartMs)
        assertEquals(10, stepped.consecutiveRunsMs.size)
        assertFalse(stepped.thermalThrottled)
        assertTrue(DimensityBenchmarkRunner.toJson(stepped).contains("Dimensity-9500-ARM64-CPU"))
    }
}

