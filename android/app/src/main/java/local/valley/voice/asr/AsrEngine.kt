package local.valley.voice.asr

data class PinnedModelManifest(
    val id: String,
    val displayName: String,
    val quantization: String,
    val sha256: String,
    val tokenizerVersion: String,
    val runtimeBackend: String,
    val executionTarget: String,
)

enum class AsrEngineMode {
    OPENAI_COMPATIBLE_API,
    PHASE1_FAKE_TEXT,
    COHERE_NANO_ARM64_CPU,
}

object ModelRegistry {
    val COHERE_NANO_Q8_BASELINE = PinnedModelManifest(
        id = "cohere-transcribe-2.0-nano-q8_0",
        displayName = "Cohere Transcribe 2.0 Nano (Q8_0)",
        quantization = "Q8_0",
        sha256 = "PENDING_VERIFICATION_ON_DEVICE",
        tokenizerVersion = "PENDING_VERIFICATION_ON_DEVICE",
        runtimeBackend = "arm64-cpu-baseline",
        executionTarget = "Dimensity-9500-ARM64-CPU",
    )
}

interface AsrEngine {
    suspend fun decodeChunk(pcmSamples: ShortArray, sessionId: String): Result<String>
}

/**
 * 阶段 1 固定假文本转写桩，用于在 Find X9 实机优先验收无障碍安全上屏、焦点守卫与小布输入法边界。
 */
class FakeTextAsrEngine(
    private val sampleText: String = "嗯，帮我把 git hub 上的 plan点md 改一下，周五发，先别合并。",
) : AsrEngine {
    override suspend fun decodeChunk(pcmSamples: ShortArray, sessionId: String): Result<String> {
        if (pcmSamples.isEmpty()) return Result.success("")
        return Result.success(sampleText)
    }
}
