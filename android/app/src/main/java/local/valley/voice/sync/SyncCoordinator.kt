package local.valley.voice.sync

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

sealed interface SyncActivityState {
    data object Idle : SyncActivityState
    data object Syncing : SyncActivityState
    data object PairingWaitingConfirm : SyncActivityState
    data class LastSuccess(val pushed: Int, val pulled: Int, val timestampMs: Long) : SyncActivityState
    data class LastError(val message: String) : SyncActivityState
}

/**
 * Android 端同步与配对协调器：
 * - 在每次听写完成、删除历史记录产生墓碑、以及 App 回到前台时自动执行单飞（single-flight）加密推拉；
 * - 使用原生 P-256 ECDH + HKDF-SHA256 + AES-256-GCM 解封桌面端交付的 256 位 CEK 并直存 Keystore；
 * - 离线模式、未配对或未配置 Worker 地址时静默跳过，绝不阻塞听写或上屏。
 */
object SyncCoordinator {
    private const val PREFS_NAME = "valley_keystore_vault"
    private const val KEY_WORKER_BASE_URL = "sync_worker_base_url"

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val syncMutex = Mutex()

    private var appContext: Context? = null
    private var vault: AndroidKeystoreVault? = null
    private var prefs: SharedPreferences? = null

    private val _workerUrl = MutableStateFlow("")
    val workerUrl: StateFlow<String> = _workerUrl.asStateFlow()

    private val _isPaired = MutableStateFlow(false)
    val isPaired: StateFlow<Boolean> = _isPaired.asStateFlow()

    private val _activity = MutableStateFlow<SyncActivityState>(SyncActivityState.Idle)
    val activity: StateFlow<SyncActivityState> = _activity.asStateFlow()

    @Synchronized
    fun init(context: Context) {
        if (appContext != null) return
        val app = context.applicationContext
        appContext = app
        val v = AndroidKeystoreVault(app)
        vault = v
        val p = app.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs = p
        _workerUrl.value = p.getString(KEY_WORKER_BASE_URL, "")?.trim().orEmpty()
        refreshPairedState()
    }

    fun setWorkerBaseUrl(url: String) {
        val cleaned = url.trim().trimEnd('/')
        prefs?.edit()?.putString(KEY_WORKER_BASE_URL, cleaned)?.apply()
        _workerUrl.value = cleaned
    }

    fun refreshPairedState() {
        val v = vault ?: return
        _isPaired.value = v.hasDeviceSyncToken() && v.hasContentEncryptionKey()
    }

    fun revokeLocalPairing() {
        vault?.revokeSyncCredentials()
        _isPaired.value = false
        _activity.value = SyncActivityState.Idle
    }

    /**
     * 触发后台自动推拉（听写完成 / 删除墓碑 / 回到前台）。
     */
    fun triggerAutoSync(reason: String) {
        if (ValleyMobileRepository.isOfflineMode()) return
        val baseUrl = _workerUrl.value
        val v = vault ?: return
        if (baseUrl.isBlank() || !v.hasDeviceSyncToken() || !v.hasContentEncryptionKey()) return

        scope.launch {
            runSyncCycle(baseUrl, v, reason)
        }
    }

    /**
     * 通过二维码 pairing_token 或 8 位手动配对码完成 P-256 ECDH 密钥交换并入库 Keystore。
     */
    fun pairWithCodeOrQr(
        tokenOrCode: String,
        workerBaseUrl: String = _workerUrl.value,
        deviceName: String = "OPPO Find X9",
        onResult: (Result<String>) -> Unit = {},
    ) {
        val cleanedUrl = workerBaseUrl.trim().trimEnd('/')
        if (cleanedUrl.isNotBlank()) {
            setWorkerBaseUrl(cleanedUrl)
        }
        val effectiveUrl = _workerUrl.value
        val v = vault
        if (effectiveUrl.isBlank() || v == null) {
            val err = IllegalStateException("请先填写同步服务地址")
            _activity.value = SyncActivityState.LastError(err.message ?: "配置缺失")
            onResult(Result.failure(err))
            return
        }

        scope.launch {
            _activity.value = SyncActivityState.PairingWaitingConfirm
            val outcome = runCatching {
                val client = SyncWorkerClient(effectiveUrl, v)
                val ephemeralPair = PairingCrypto.generateEphemeralP256KeyPair()
                val pubSpkiB64 = PairingCrypto.exportPublicKeySpkiB64(ephemeralPair)

                val claimed = client.claimPairing(
                    tokenOrManualCode = tokenOrCode,
                    deviceName = deviceName,
                    ephemeralPubKeyB64 = pubSpkiB64,
                ).getOrThrow()

                var delivered: PollPairingResponse? = null
                repeat(45) {
                    val polled = client.pollPairing(
                        pairingToken = claimed.pairingToken,
                        targetDeviceId = claimed.targetDeviceId,
                    ).getOrThrow()
                    if (polled.status == "delivered" &&
                        !polled.deviceToken.isNullOrBlank() &&
                        !polled.encryptedBundleB64.isNullOrBlank()
                    ) {
                        delivered = polled
                        return@repeat
                    }
                    delay(2_000L)
                }

                val finalDelivery = delivered ?: error("等待电脑确认超时")
                val cek = PairingCrypto.unwrapCek(
                    encryptedBundleB64 = finalDelivery.encryptedBundleB64!!,
                    targetKeyPair = ephemeralPair,
                    pairingToken = claimed.pairingToken,
                )
                v.storeSyncCredentials(finalDelivery.deviceToken!!, cek)
                cek.fill(0)
                refreshPairedState()
                finalDelivery.deviceId ?: claimed.targetDeviceId
            }

            outcome.onSuccess { deviceId ->
                _activity.value = SyncActivityState.Idle
                onResult(Result.success(deviceId))
                runSyncCycle(effectiveUrl, v, "pairing_completed")
            }.onFailure { err ->
                if (err is CancellationException) throw err
                _activity.value = SyncActivityState.LastError(err.message ?: "配对失败")
                onResult(Result.failure(err))
            }
        }
    }

    private suspend fun runSyncCycle(baseUrl: String, vault: AndroidKeystoreVault, reason: String) {
        syncMutex.withLock {
            if (ValleyMobileRepository.isOfflineMode()) return
            _activity.value = SyncActivityState.Syncing
            val client = SyncWorkerClient(baseUrl, vault)
            val result = runCatching {
                val pushed = client.pushPendingOutbox().getOrThrow()
                var pulledTotal = 0
                var pages = 0
                while (pages < 10) {
                    val pulled = client.pullNextPage(limit = 100).getOrThrow()
                    pulledTotal += pulled
                    pages += 1
                    if (pulled < 100) break
                }
                pushed to pulledTotal
            }

            result.onSuccess { (pushed, pulled) ->
                _activity.value = SyncActivityState.LastSuccess(
                    pushed = pushed,
                    pulled = pulled,
                    timestampMs = System.currentTimeMillis(),
                )
            }.onFailure { err ->
                if (err is CancellationException) throw err
                val msg = err.message.orEmpty()
                if (msg.contains("HTTP 401")) {
                    vault.revokeSyncCredentials()
                    _isPaired.value = false
                    _activity.value = SyncActivityState.LastError("设备令牌已吊销")
                } else {
                    _activity.value = SyncActivityState.LastError("同步暂不可用 ($reason)")
                }
            }
        }
    }
}
