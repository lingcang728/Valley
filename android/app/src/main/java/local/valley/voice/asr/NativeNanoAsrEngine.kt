package local.valley.voice.asr

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.Closeable

/**
 * 原生 ARM64 C++ JNI 声明层，对应 `libvalley_nano_jni.so`。
 */
object ValleyNanoJni {
    @Volatile
    var isNativeLoaded: Boolean = false
        private set

    init {
        isNativeLoaded = runCatching {
            System.loadLibrary("valley_nano_jni")
            true
        }.getOrDefault(false)
    }

    external fun nativeInitContext(modelPath: String, numThreads: Int, useMmap: Boolean): Long
    external fun nativeDecodePcm16(handle: Long, pcm16: ShortArray, sampleRateHz: Int, sessionId: String): String
    external fun nativeGetPeakRssKb(): Long
    external fun nativeReleaseContext(handle: Long)
}

/**
 * 阶段 2 Cohere Transcribe 2.0 Nano (Q8_0) ARM64 CPU 离线推理桥接引擎。
 * 约束：
 * - 严格先经 `ModelArtifactDownloader.verifyInstalled` 核验 SHA-256，拒绝未锁定/损坏模型；
 * - 默认不自动替代阶段 1 假文本，仅在用户于设置页手动切换至离线模型后启用。
 */
class NativeNanoAsrEngine(
    private val downloader: ModelArtifactDownloader,
    private val manifest: PinnedModelManifest = ModelRegistry.COHERE_NANO_Q8_BASELINE,
    private val numThreads: Int = 4,
    private val useMmap: Boolean = true,
) : AsrEngine, Closeable {

    @Volatile
    private var nativeHandle: Long = 0L

    @Synchronized
    fun ensureInitialized(): Result<Long> {
        if (nativeHandle != 0L) return Result.success(nativeHandle)
        if (!ValleyNanoJni.isNativeLoaded) {
            return Result.failure(IllegalStateException("ARM64 JNI 运行库未加载"))
        }
        if (!downloader.verifyInstalled(manifest)) {
            return Result.failure(IllegalStateException("模型未安装或 SHA-256 未锁定"))
        }
        val path = downloader.targetFile(manifest).absolutePath
        val handle = ValleyNanoJni.nativeInitContext(path, numThreads, useMmap)
        if (handle == 0L) {
            return Result.failure(IllegalStateException("原生模型上下文初始化失败"))
        }
        nativeHandle = handle
        return Result.success(handle)
    }

    override suspend fun decodeChunk(pcmSamples: ShortArray, sessionId: String): Result<String> =
        withContext(Dispatchers.Default) {
            if (pcmSamples.isEmpty()) return@withContext Result.success("")
            val handleRes = ensureInitialized()
            if (handleRes.isFailure) {
                return@withContext Result.failure(handleRes.exceptionOrNull()!!)
            }
            val text = ValleyNanoJni.nativeDecodePcm16(
                handle = handleRes.getOrThrow(),
                pcm16 = pcmSamples,
                sampleRateHz = 16_000,
                sessionId = sessionId,
            )
            Result.success(text)
        }

    fun samplePeakRssKb(): Long =
        if (ValleyNanoJni.isNativeLoaded) ValleyNanoJni.nativeGetPeakRssKb() else 0L

    @Synchronized
    override fun close() {
        val h = nativeHandle
        nativeHandle = 0L
        if (h != 0L && ValleyNanoJni.isNativeLoaded) {
            ValleyNanoJni.nativeReleaseContext(h)
        }
    }
}
