package local.valley.voice.asr

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.roundToLong

@Serializable
data class DimensityBenchmarkReport(
    val deviceModel: String,
    val executionTarget: String,
    val modelId: String,
    val coldStartMs: Long,
    val p50ReleaseToReadyMs: Long,
    val p95ReleaseToReadyMs: Long,
    val peakRssMb: Double,
    val consecutiveRunsMs: List<Long>,
    val earlyAvgMs: Long,
    val lateAvgMs: Long,
    val thermalDriftRatio: Double,
    val thermalThrottled: Boolean,
)

/**
 * OPPO Find X9 (天玑 9500 ARM64 CPU) 端侧离线转写基线压测器。
 * 采集四项核心验收指标：
 * 1. 冷启动耗时 (coldStartMs)
 * 2. 松手到可用 P50 / P95 延迟 (p50ReleaseToReadyMs / p95ReleaseToReadyMs)
 * 3. 峰值内存 (peakRssMb，优先读原生 /proc/self/status VmHWM)
 * 4. 连续 10 次发热降速比 (runs 8..10 均值 / runs 1..3 均值)
 */
object DimensityBenchmarkRunner {
    private val json = Json { prettyPrint = true; encodeDefaults = true }

    suspend fun runTenRoundBaseline(
        deviceModel: String = "OPPO Find X9 (PLJ110)",
        executionTarget: String = "Dimensity-9500-ARM64-CPU",
        modelId: String = ModelRegistry.COHERE_NANO_Q8_BASELINE.id,
        samplePcm16: ShortArray = buildSyntheticSpeechPcm16(durationSeconds = 5),
        rounds: Int = 10,
        initBlock: suspend () -> Unit,
        decodeOnce: suspend (ShortArray, Int) -> Result<String>,
        samplePeakRssKb: () -> Long = {
            if (ValleyNanoJni.isNativeLoaded) {
                ValleyNanoJni.nativeGetPeakRssKb()
            } else {
                val rt = Runtime.getRuntime()
                (rt.totalMemory() - rt.freeMemory()) / 1024L
            }
        },
        nowNanos: () -> Long = { System.nanoTime() },
    ): DimensityBenchmarkReport {
        require(rounds >= 3) { "Benchmark requires at least 3 rounds" }

        val tInit0 = nowNanos()
        initBlock()
        val coldStartMs = ((nowNanos() - tInit0) / 1_000_000L).coerceAtLeast(0L)

        val runsMs = ArrayList<Long>(rounds)
        var maxRssKb = samplePeakRssKb()

        for (i in 0 until rounds) {
            val t0 = nowNanos()
            decodeOnce(samplePcm16, i).getOrThrow()
            val elapsedMs = ((nowNanos() - t0) / 1_000_000L).coerceAtLeast(0L)
            runsMs.add(elapsedMs)
            maxRssKb = max(maxRssKb, samplePeakRssKb())
        }

        return summarize(
            deviceModel = deviceModel,
            executionTarget = executionTarget,
            modelId = modelId,
            coldStartMs = coldStartMs,
            consecutiveRunsMs = runsMs,
            peakRssKb = maxRssKb,
        )
    }

    fun summarize(
        deviceModel: String,
        executionTarget: String,
        modelId: String,
        coldStartMs: Long,
        consecutiveRunsMs: List<Long>,
        peakRssKb: Long,
    ): DimensityBenchmarkReport {
        val sorted = consecutiveRunsMs.sorted()
        val p50 = percentileNearestRank(sorted, 0.50)
        val p95 = percentileNearestRank(sorted, 0.95)

        val window = minOf(3, consecutiveRunsMs.size)
        val earlyAvg = consecutiveRunsMs.take(window).average().roundToLong().coerceAtLeast(1L)
        val lateAvg = consecutiveRunsMs.takeLast(window).average().roundToLong()
        val driftRatio = (lateAvg.toDouble() / earlyAvg.toDouble()).let {
            kotlin.math.round(it * 100.0) / 100.0
        }
        val peakMb = kotlin.math.round((peakRssKb.toDouble() / 1024.0) * 10.0) / 10.0

        return DimensityBenchmarkReport(
            deviceModel = deviceModel,
            executionTarget = executionTarget,
            modelId = modelId,
            coldStartMs = coldStartMs,
            p50ReleaseToReadyMs = p50,
            p95ReleaseToReadyMs = p95,
            peakRssMb = peakMb,
            consecutiveRunsMs = consecutiveRunsMs,
            earlyAvgMs = earlyAvg,
            lateAvgMs = lateAvg,
            thermalDriftRatio = driftRatio,
            thermalThrottled = driftRatio >= 1.25,
        )
    }

    fun toJson(report: DimensityBenchmarkReport): String = json.encodeToString(report)

    internal fun percentileNearestRank(sortedAsc: List<Long>, quantile: Double): Long {
        if (sortedAsc.isEmpty()) return 0L
        val idx = (ceil(quantile * sortedAsc.size).toInt() - 1).coerceIn(0, sortedAsc.lastIndex)
        return sortedAsc[idx]
    }

    fun buildSyntheticSpeechPcm16(sampleRateHz: Int = 16_000, durationSeconds: Int = 5): ShortArray {
        val total = sampleRateHz * durationSeconds
        return ShortArray(total) { i ->
            val t = i.toDouble() / sampleRateHz.toDouble()
            (kotlin.math.sin(2.0 * Math.PI * 220.0 * t) * 4800.0).toInt().toShort()
        }
    }
}
