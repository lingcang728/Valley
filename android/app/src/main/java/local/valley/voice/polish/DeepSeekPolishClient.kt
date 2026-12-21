package local.valley.voice.polish

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import local.valley.voice.sync.DictationMode
import java.io.IOException
import java.io.OutputStreamWriter
import java.net.HttpURLConnection
import java.net.URL

data class PolishOutcome(
    val text: String,
    val usedPolish: Boolean,
    val briefNote: String? = null,
)

@Serializable
private data class DeepSeekMessage(
    val role: String,
    val content: String,
)

@Serializable
private data class DeepSeekThinking(
    val type: String = "disabled",
)

@Serializable
private data class DeepSeekChatRequest(
    val model: String,
    val messages: List<DeepSeekMessage>,
    val temperature: Double = 0.0,
    val stream: Boolean = false,
    val thinking: DeepSeekThinking? = null,
)

@Serializable
private data class DeepSeekChoice(
    val message: DeepSeekMessage? = null,
)

@Serializable
private data class DeepSeekChatResponse(
    val choices: List<DeepSeekChoice> = emptyList(),
)

/**
 * 移动端可选云端整理客户端（直连 DeepSeek，Worker 不代理）。
 * 约束：
 * - 默认忠实听写完全不发请求；
 * - 首版关闭读屏，仅发送本次忠实转写文本；
 * - 未配置 Keystore 凭据、离线、超时或接口异常时，静默回退忠实稿并附简短提示，绝不阻塞上屏。
 */
class DeepSeekPolishClient(
    private val endpointUrl: String = "https://api.deepseek.com/v1/chat/completions",
    private val model: String = "deepseek-flash",
    private val timeoutMs: Int = 15_000,
    private val httpInvoker: (suspend (apiKey: String, requestJson: String) -> String)? = null,
) {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = false }

    suspend fun polishOrFallback(
        faithfulText: String,
        mode: DictationMode,
        apiKeyProvider: () -> String?,
        isOffline: Boolean,
    ): PolishOutcome {
        if (faithfulText.isBlank() || mode == DictationMode.FAITHFUL) {
            return PolishOutcome(text = faithfulText, usedPolish = false, briefNote = null)
        }
        if (isOffline) {
            return PolishOutcome(text = faithfulText, usedPolish = false, briefNote = "离线，已用忠实稿")
        }
        val apiKey = apiKeyProvider()?.trim().orEmpty()
        if (apiKey.isEmpty()) {
            return PolishOutcome(text = faithfulText, usedPolish = false, briefNote = "未配置 Key，已用忠实稿")
        }

        val req = DeepSeekChatRequest(
            model = model,
            messages = listOf(
                DeepSeekMessage(
                    role = "system",
                    content = "你是忠实语音整理助手。仅修正明显口误、改口与标点，保留否定词、数字、文件名、情绪语气词与中英专名，绝不脑补未说出的词、不扩写、不总结，只输出最终文本。",
                ),
                DeepSeekMessage(role = "user", content = faithfulText),
            ),
            thinking = if (endpointUrl.contains("api.deepseek.com")) DeepSeekThinking("disabled") else null,
        )

        return try {
            val payload = json.encodeToString(req)
            val body = invokeWithRetry(apiKey, payload)
            val parsed = json.decodeFromString<DeepSeekChatResponse>(body)
            val cleaned = parsed.choices.firstOrNull()?.message?.content?.trim().orEmpty()
            if (cleaned.isEmpty()) {
                PolishOutcome(text = faithfulText, usedPolish = false, briefNote = "整理为空，已用忠实稿")
            } else {
                PolishOutcome(text = cleaned, usedPolish = true, briefNote = null)
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Throwable) {
            PolishOutcome(text = faithfulText, usedPolish = false, briefNote = "整理超时，已用忠实稿")
        }
    }

    private suspend fun invokeWithRetry(apiKey: String, payload: String): String {
        var lastErr: IOException? = null
        for (attempt in 0..1) {
            try {
                return httpInvoker?.invoke(apiKey, payload) ?: postJson(apiKey, payload)
            } catch (ce: CancellationException) {
                throw ce
            } catch (io: IOException) {
                lastErr = io
                if (attempt == 0) delay(180L)
            }
        }
        throw lastErr ?: IOException("DeepSeek IO error")
    }

    private suspend fun postJson(apiKey: String, payload: String): String = withContext(Dispatchers.IO) {
        val conn = (URL(endpointUrl).openConnection() as HttpURLConnection).apply {
            requestMethod = "POST"
            connectTimeout = timeoutMs
            readTimeout = timeoutMs
            doOutput = true
            setRequestProperty("Authorization", "Bearer $apiKey")
            setRequestProperty("Content-Type", "application/json; charset=utf-8")
        }
        try {
            OutputStreamWriter(conn.outputStream, Charsets.UTF_8).use { it.write(payload) }
            val code = conn.responseCode
            if (code !in 200..299) {
                throw IllegalStateException("DeepSeek HTTP $code")
            }
            conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
        } finally {
            conn.disconnect()
        }
    }
}
