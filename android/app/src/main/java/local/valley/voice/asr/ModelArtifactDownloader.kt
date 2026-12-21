package local.valley.voice.asr

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

sealed interface ModelDownloadState {
    data object Idle : ModelDownloadState
    data class Downloading(val bytesDownloaded: Long, val totalBytes: Long) : ModelDownloadState
    data object VerifyingSha256 : ModelDownloadState
    data class Ready(val file: File, val sha256Hex: String) : ModelDownloadState
    data class Failed(val reason: String) : ModelDownloadState
}

/**
 * 端侧 Cohere Transcribe 2.0 Nano 模型工件下载与 SHA-256 校验器。
 * - 阶段 1 仍默认走 FakeTextAsrEngine 验收安全上屏；
 * - 下载一律先落盘 *.part 临时文件，全量计算 SHA-256 与 PinnedModelManifest 一致后才原子重命名；
 * - 拒绝未锁定占位哈希（PENDING_VERIFICATION_ON_DEVICE），校验失败立即删除损坏临时文件。
 */
class ModelArtifactDownloader(
    private val modelsDir: File,
    private val connectTimeoutMs: Int = 15_000,
    private val readTimeoutMs: Int = 30_000,
) {
    private val _state = MutableStateFlow<ModelDownloadState>(ModelDownloadState.Idle)
    val state: StateFlow<ModelDownloadState> = _state.asStateFlow()

    fun targetFile(manifest: PinnedModelManifest): File =
        File(modelsDir, "${manifest.id}.bin")

    fun verifyInstalled(manifest: PinnedModelManifest): Boolean {
        if (!isValidPinnedSha256(manifest.sha256)) return false
        val file = targetFile(manifest)
        if (!file.isFile || file.length() <= 0L) return false
        return computeSha256Hex(file).equals(manifest.sha256, ignoreCase = true)
    }

    suspend fun downloadAndVerify(
        manifest: PinnedModelManifest,
        downloadUrl: String,
    ): Result<File> = withContext(Dispatchers.IO) {
        if (!isValidPinnedSha256(manifest.sha256)) {
            val msg = "模型哈希尚未在真机定版，拒绝下载未锁定工件"
            _state.value = ModelDownloadState.Failed(msg)
            return@withContext Result.failure(IllegalStateException(msg))
        }

        if (verifyInstalled(manifest)) {
            val ready = targetFile(manifest)
            _state.value = ModelDownloadState.Ready(ready, manifest.sha256.lowercase())
            return@withContext Result.success(ready)
        }

        if (!modelsDir.exists() && !modelsDir.mkdirs()) {
            val msg = "无法创建模型目录"
            _state.value = ModelDownloadState.Failed(msg)
            return@withContext Result.failure(IllegalStateException(msg))
        }

        val finalFile = targetFile(manifest)
        val partFile = File(modelsDir, "${manifest.id}.bin.part")
        var connection: HttpURLConnection? = null

        try {
            connection = (URL(downloadUrl).openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = connectTimeoutMs
                readTimeout = readTimeoutMs
                instanceFollowRedirects = true
            }

            val code = connection.responseCode
            if (code !in 200..299) {
                val msg = "下载失败 (HTTP $code)"
                _state.value = ModelDownloadState.Failed(msg)
                return@withContext Result.failure(IllegalStateException(msg))
            }

            val totalBytes = connection.contentLengthLong
            val digest = MessageDigest.getInstance("SHA-256")
            var downloaded = 0L

            connection.inputStream.use { input ->
                FileOutputStream(partFile).use { output ->
                    val buffer = ByteArray(64 * 1024)
                    while (isActive) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        if (read > 0) {
                            output.write(buffer, 0, read)
                            digest.update(buffer, 0, read)
                            downloaded += read
                            _state.value = ModelDownloadState.Downloading(downloaded, totalBytes)
                        }
                    }
                }
            }

            if (!isActive) {
                partFile.delete()
                _state.value = ModelDownloadState.Idle
                throw CancellationException("model download cancelled")
            }

            _state.value = ModelDownloadState.VerifyingSha256
            val actualHash = digest.digest().toHexString()
            if (!actualHash.equals(manifest.sha256, ignoreCase = true)) {
                partFile.delete()
                val msg = "SHA-256 校验不通过，已丢弃文件"
                _state.value = ModelDownloadState.Failed(msg)
                return@withContext Result.failure(SecurityException(msg))
            }

            if (finalFile.exists()) finalFile.delete()
            if (!partFile.renameTo(finalFile)) {
                partFile.delete()
                val msg = "原子落盘失败"
                _state.value = ModelDownloadState.Failed(msg)
                return@withContext Result.failure(IllegalStateException(msg))
            }

            _state.value = ModelDownloadState.Ready(finalFile, actualHash)
            Result.success(finalFile)
        } catch (ce: CancellationException) {
            partFile.delete()
            _state.value = ModelDownloadState.Idle
            throw ce
        } catch (t: Throwable) {
            partFile.delete()
            val msg = t.message ?: "模型下载异常"
            _state.value = ModelDownloadState.Failed(msg)
            Result.failure(t)
        } finally {
            connection?.disconnect()
        }
    }

    companion object {
        private val SHA256_REGEX = Regex("^[0-9a-fA-F]{64}$")

        fun isValidPinnedSha256(hash: String): Boolean = SHA256_REGEX.matches(hash.trim())

        fun computeSha256Hex(file: File): String {
            val digest = MessageDigest.getInstance("SHA-256")
            FileInputStream(file).use { input ->
                val buffer = ByteArray(64 * 1024)
                while (true) {
                    val read = input.read(buffer)
                    if (read < 0) break
                    if (read > 0) digest.update(buffer, 0, read)
                }
            }
            return digest.digest().toHexString()
        }

        fun computeSha256Hex(bytes: ByteArray): String =
            MessageDigest.getInstance("SHA-256").digest(bytes).toHexString()

        private fun ByteArray.toHexString(): String =
            joinToString(separator = "") { b -> "%02x".format(b) }
    }
}
