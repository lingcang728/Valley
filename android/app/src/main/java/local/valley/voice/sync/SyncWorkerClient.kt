package local.valley.voice.sync

import android.util.Base64
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import local.valley.voice.text.EffectiveDictionarySnapshot
import java.io.OutputStreamWriter
import java.net.HttpURLConnection
import java.net.URL

@Serializable
data class ClaimPairingRequest(
    @SerialName("pairing_token") val pairingToken: String? = null,
    @SerialName("pairing_code") val pairingCode: String? = null,
    @SerialName("target_device_name") val targetDeviceName: String,
    @SerialName("target_ephemeral_pub_key_b64") val targetEphemeralPubKeyB64: String,
)

@Serializable
data class ClaimPairingResponse(
    @SerialName("pairing_token") val pairingToken: String,
    @SerialName("target_device_id") val targetDeviceId: String,
    val status: String,
)

@Serializable
data class PollPairingResponse(
    val status: String,
    @SerialName("device_id") val deviceId: String? = null,
    @SerialName("device_token") val deviceToken: String? = null,
    @SerialName("encrypted_bundle_b64") val encryptedBundleB64: String? = null,
)

@Serializable
data class WorkerEnvelopeDto(
    @SerialName("server_rev") val serverRev: Long = 0L,
    @SerialName("op_id") val opId: String,
    @SerialName("opaque_record_key") val opaqueRecordKey: String,
    val kind: String,
    @SerialName("source_device_id") val sourceDeviceId: String,
    @SerialName("actor_device_id") val actorDeviceId: String = "",
    @SerialName("key_version") val keyVersion: Int = 1,
    @SerialName("nonce_b64") val nonceB64: String,
    @SerialName("ciphertext_b64") val ciphertextB64: String,
)

@Serializable
private data class PushRequestDto(val operations: List<WorkerEnvelopeDto>)

@Serializable
data class PushAckDto(
    @SerialName("op_id") val opId: String,
    @SerialName("server_rev") val serverRev: Long,
    val status: String,
)

@Serializable
private data class PushResponseDto(val acks: List<PushAckDto>)

@Serializable
private data class PullResponseDto(
    val envelopes: List<WorkerEnvelopeDto>,
    @SerialName("next_pull_cursor") val nextPullCursor: Long,
    @SerialName("has_more") val hasMore: Boolean,
)

/**
 * Cloudflare Worker + D1 E2EE 同步客户端：
 * - 支持二维码 pairing_token 与 8 位手动配对码双通道认领；
 * - 推送前在本机以 AES-256-GCM 封装密文信封，服务端永不接触明文；
 * - 推送仅按 op_id 清理本地 outbox，绝不覆盖 pull_cursor；
 * - 拉取使用独立 pull_cursor 分页解密并落地 SQLite。
 */
class SyncWorkerClient(
    private val baseUrl: String,
    private val vault: AndroidKeystoreVault,
    private val timeoutMs: Int = 10_000,
) {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = false }
    private val normalizedBase = baseUrl.trimEnd('/')

    suspend fun claimPairing(
        tokenOrManualCode: String,
        deviceName: String,
        ephemeralPubKeyB64: String,
    ): Result<ClaimPairingResponse> = withContext(Dispatchers.IO) {
        runCatching {
            val trimmed = tokenOrManualCode.trim()
            val req = if (trimmed.startsWith("pair_")) {
                ClaimPairingRequest(
                    pairingToken = trimmed,
                    targetDeviceName = deviceName,
                    targetEphemeralPubKeyB64 = ephemeralPubKeyB64,
                )
            } else {
                ClaimPairingRequest(
                    pairingCode = trimmed.uppercase(),
                    targetDeviceName = deviceName,
                    targetEphemeralPubKeyB64 = ephemeralPubKeyB64,
                )
            }
            val body = requestJson("POST", "/v1/pairing/claim", json.encodeToString(req), bearer = null)
            json.decodeFromString<ClaimPairingResponse>(body)
        }
    }

    suspend fun pollPairing(
        pairingToken: String,
        targetDeviceId: String,
    ): Result<PollPairingResponse> = withContext(Dispatchers.IO) {
        runCatching {
            val payload = """{"pairing_token":"$pairingToken","target_device_id":"$targetDeviceId"}"""
            val body = requestJson("POST", "/v1/pairing/poll", payload, bearer = null)
            json.decodeFromString<PollPairingResponse>(body)
        }
    }

    suspend fun pushPendingOutbox(): Result<Int> = withContext(Dispatchers.IO) {
        runCatching {
            val token = vault.readDeviceSyncTokenInternal()
                ?: error("未配置设备同步令牌")
            val cek = vault.readContentEncryptionKeyInternal()
                ?: error("未配置内容加密密钥")

            val pending = ValleyMobileRepository.pendingOutbox(limit = 50)
            if (pending.isEmpty()) return@runCatching 0

            val operations = pending.map { item ->
                val aad = "${item.opId}:${item.kind}:1".toByteArray(Charsets.UTF_8)
                val sealed = EnvelopeCrypto.seal(cek, item.payloadJson.toByteArray(Charsets.UTF_8), aad)
                WorkerEnvelopeDto(
                    opId = item.opId,
                    opaqueRecordKey = item.opaqueRecordKey,
                    kind = item.kind,
                    sourceDeviceId = ValleyMobileRepository.DEVICE_ID,
                    keyVersion = 1,
                    nonceB64 = Base64.encodeToString(sealed.nonce, Base64.NO_WRAP),
                    ciphertextB64 = Base64.encodeToString(sealed.ciphertext, Base64.NO_WRAP),
                )
            }

            val body = requestJson("POST", "/v1/sync/push", json.encodeToString(PushRequestDto(operations)), bearer = token)
            val parsed = json.decodeFromString<PushResponseDto>(body)
            ValleyMobileRepository.ackOutboxOps(parsed.acks.map { it.opId })
            parsed.acks.size
        }
    }

    suspend fun pullNextPage(limit: Int = 100): Result<Int> = withContext(Dispatchers.IO) {
        runCatching {
            val token = vault.readDeviceSyncTokenInternal()
                ?: error("未配置设备同步令牌")
            val cek = vault.readContentEncryptionKeyInternal()
                ?: error("未配置内容加密密钥")

            val afterRev = ValleyMobileRepository.cursorState.value.pullCursor
            val body = requestJson("GET", "/v1/sync/pull?after_rev=$afterRev&limit=$limit", payload = null, bearer = token)
            val parsed = json.decodeFromString<PullResponseDto>(body)

            val puts = mutableListOf<AllowlistedHistoryPayload>()
            val tombstones = mutableListOf<HistoryTombstonePayload>()
            var latestDict: EffectiveDictionarySnapshot? = null

            for (env in parsed.envelopes) {
                val aad = "${env.opId}:${env.kind}:${env.keyVersion}".toByteArray(Charsets.UTF_8)
                val nonce = Base64.decode(env.nonceB64, Base64.NO_WRAP)
                val ciphertext = Base64.decode(env.ciphertextB64, Base64.NO_WRAP)
                val plain = EnvelopeCrypto.open(cek, nonce, ciphertext, aad).toString(Charsets.UTF_8)

                when (env.kind) {
                    "history_put" -> puts.add(json.decodeFromString(plain))
                    "history_tombstone" -> tombstones.add(json.decodeFromString(plain))
                    "effective_dict" -> {
                        val snap = json.decodeFromString<EffectiveDictionarySnapshot>(plain)
                        if (latestDict == null || snap.version > latestDict.version) {
                            latestDict = snap
                        }
                    }
                }
            }

            ValleyMobileRepository.applyPulledBatch(
                puts = puts,
                tombstones = tombstones,
                dictionarySnapshot = latestDict,
                nextPullCursor = parsed.nextPullCursor,
            )
            parsed.envelopes.size
        }
    }

    private fun requestJson(method: String, path: String, payload: String?, bearer: String?): String {
        val conn = (URL("$normalizedBase$path").openConnection() as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = timeoutMs
            readTimeout = timeoutMs
            setRequestProperty("Accept", "application/json")
            if (bearer != null) {
                setRequestProperty("Authorization", "Bearer $bearer")
            }
            if (payload != null) {
                doOutput = true
                setRequestProperty("Content-Type", "application/json; charset=utf-8")
            }
        }
        return try {
            if (payload != null) {
                OutputStreamWriter(conn.outputStream, Charsets.UTF_8).use { it.write(payload) }
            }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            val text = stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() }.orEmpty()
            if (code !in 200..299) {
                throw IllegalStateException("Sync Worker HTTP $code: $text")
            }
            text
        } finally {
            conn.disconnect()
        }
    }
}
