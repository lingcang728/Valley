package local.valley.voice.asr

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

@Serializable
private data class TranscriptionResponse(
    val text: String = "",
)

/**
 * 兼容 OpenAI `/audio/transcriptions` 协议的真实语音转写引擎（默认支持 SiliconFlow SenseVoiceSmall / Whisper / 自建局域网 ASR）。
 * 将 AudioRecord 采集的 16kHz 单声道 PCM16 编码为标准 RIFF WAV 后上传，遇瞬时网络抖动自动重试一次。
 */
class OpenAiCompatibleAsrEngine(
    private val endpointProvider: () -> String,
    private val modelProvider: () -> String,
    private val apiKeyProvider: () -> String?,
    private val sampleRateHz: Int = 16_000,
    private val timeoutMs: Int = 20_000,
) : AsrEngine {

    private val json = Json { ignoreUnknownKeys = true }

    override suspend fun decodeChunk(pcmSamples: ShortArray, sessionId: String): Result<String> =
        withContext(Dispatchers.IO) {
            if (pcmSamples.isEmpty()) return@withContext Result.success("")
            val endpoint = endpointProvider().trim()
            if (endpoint.isEmpty()) {
                return@withContext Result.failure(IllegalStateException("未配置语音识别接口地址"))
            }
            val model = modelProvider().trim().ifEmpty { DEFAULT_MODEL }
            val apiKey = apiKeyProvider()?.trim().orEmpty()
            val wavBytes = encodePcm16ToWav(pcmSamples, sampleRateHz)

            var lastError: Throwable? = null
            for (attempt in 0..1) {
                try {
                    val body = postMultipartWav(endpoint, model, apiKey, wavBytes)
                    val trimmedBody = body.trim()
                    val text = if (trimmedBody.startsWith("{")) {
                        json.decodeFromString<TranscriptionResponse>(trimmedBody).text.trim()
                    } else {
                        trimmedBody
                    }
                    return@withContext Result.success(text)
                } catch (ce: CancellationException) {
                    throw ce
                } catch (io: IOException) {
                    lastError = io
                    if (attempt == 0) delay(180L)
                } catch (t: Throwable) {
                    return@withContext Result.failure(t)
                }
            }
            Result.failure(lastError ?: IOException("语音识别网络异常"))
        }

    private fun postMultipartWav(
        endpoint: String,
        model: String,
        apiKey: String,
        wavBytes: ByteArray,
    ): String {
        val boundary = "----ValleyBoundary${UUID.randomUUID().toString().replace("-", "")}"
        val conn = (URL(endpoint).openConnection() as HttpURLConnection).apply {
            requestMethod = "POST"
            connectTimeout = timeoutMs
            readTimeout = timeoutMs
            doOutput = true
            setRequestProperty("Content-Type", "multipart/form-data; boundary=$boundary")
            if (apiKey.isNotEmpty()) {
                setRequestProperty("Authorization", "Bearer $apiKey")
            }
        }
        try {
            DataOutputStream(conn.outputStream).use { out ->
                fun writeField(name: String, value: String) {
                    out.writeBytes("--$boundary\r\n")
                    out.writeBytes("Content-Disposition: form-data; name=\"$name\"\r\n\r\n")
                    out.write(value.toByteArray(Charsets.UTF_8))
                    out.writeBytes("\r\n")
                }
                writeField("model", model)
                writeField("language", "zh")
                out.writeBytes("--$boundary\r\n")
                out.writeBytes("Content-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\n")
                out.writeBytes("Content-Type: audio/wav\r\n\r\n")
                out.write(wavBytes)
                out.writeBytes("\r\n--$boundary--\r\n")
                out.flush()
            }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            val body = stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() }.orEmpty()
            if (code !in 200..299) {
                val snippet = body.take(160).replace("\n", " ")
                throw IllegalStateException("ASR HTTP $code: $snippet")
            }
            return body
        } finally {
            conn.disconnect()
        }
    }

    companion object {
        const val DEFAULT_ENDPOINT = "https://api.siliconflow.cn/v1/audio/transcriptions"
        const val DEFAULT_MODEL = "FunAudioLLM/SenseVoiceSmall"

        fun encodePcm16ToWav(samples: ShortArray, sampleRateHz: Int = 16_000): ByteArray {
            val dataBytes = samples.size * 2
            val out = ByteArrayOutputStream(44 + dataBytes)
            val header = ByteBuffer.allocate(44).order(ByteOrder.LITTLE_ENDIAN).apply {
                put("RIFF".toByteArray(Charsets.US_ASCII))
                putInt(36 + dataBytes)
                put("WAVE".toByteArray(Charsets.US_ASCII))
                put("fmt ".toByteArray(Charsets.US_ASCII))
                putInt(16) // PCM fmt chunk size
                putShort(1) // PCM format
                putShort(1) // mono
                putInt(sampleRateHz)
                putInt(sampleRateHz * 2) // byte rate
                putShort(2) // block align
                putShort(16) // bits per sample
                put("data".toByteArray(Charsets.US_ASCII))
                putInt(dataBytes)
            }
            out.write(header.array())
            val pcmBuf = ByteBuffer.allocate(dataBytes).order(ByteOrder.LITTLE_ENDIAN)
            for (s in samples) pcmBuf.putShort(s)
            out.write(pcmBuf.array())
            return out.toByteArray()
        }
    }
}
