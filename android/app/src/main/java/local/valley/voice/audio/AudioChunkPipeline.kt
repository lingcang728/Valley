package local.valley.voice.audio

import kotlin.math.abs

data class AudioChunk(
    val startFrame: Int,
    val endFrame: Int,
    val overlapped: Boolean,
    val samples: ShortArray,
)

data class PcmHealthSnapshot(
    val totalFrames: Int,
    val decodedCursorFrames: Int,
    val peakAmplitude: Int,
    val hasValidAudio: Boolean,
)

/**
 * 16kHz PCM 分段与 1.2s 重叠缓冲管道。
 * 解码失败时绝不推进 decodedCursorFrames，确保原文不会丢失。
 */
class AudioChunkPipeline(
    private val sampleRateHz: Int = 16_000,
    chunkDurationMs: Int = 15_000,
    overlapDurationMs: Int = 1_200,
    private val minValidPeakAmplitude: Int = 250,
) {
    private val chunkFrames = (sampleRateHz * chunkDurationMs) / 1000
    private val overlapFrames = (sampleRateHz * overlapDurationMs) / 1000

    private val buffer = ArrayList<Short>()
    private var decodedCursorFrames = 0
    private var peakAmplitude = 0

    @Synchronized
    fun reset() {
        buffer.clear()
        decodedCursorFrames = 0
        peakAmplitude = 0
    }

    @Synchronized
    fun appendPcm(samples: ShortArray) {
        for (s in samples) {
            buffer.add(s)
            val amp = abs(s.toInt())
            if (amp > peakAmplitude) peakAmplitude = amp
        }
    }

    @Synchronized
    fun nextPendingChunk(flush: Boolean): AudioChunk? {
        val total = buffer.size
        val pending = total - decodedCursorFrames
        if (pending <= 0) return null
        if (!flush && pending < chunkFrames) return null

        val overlapped = decodedCursorFrames > 0
        val start = if (overlapped) (decodedCursorFrames - overlapFrames).coerceAtLeast(0) else 0
        val end = if (flush) total else (decodedCursorFrames + chunkFrames).coerceAtMost(total)
        val out = ShortArray(end - start) { idx -> buffer[start + idx] }
        return AudioChunk(startFrame = start, endFrame = end, overlapped = overlapped, samples = out)
    }

    @Synchronized
    fun markChunkDecoded(endFrame: Int) {
        if (endFrame > decodedCursorFrames) {
            decodedCursorFrames = endFrame.coerceAtMost(buffer.size)
        }
    }

    @Synchronized
    fun health(): PcmHealthSnapshot = PcmHealthSnapshot(
        totalFrames = buffer.size,
        decodedCursorFrames = decodedCursorFrames,
        peakAmplitude = peakAmplitude,
        hasValidAudio = buffer.isNotEmpty() && peakAmplitude >= minValidPeakAmplitude,
    )
}
