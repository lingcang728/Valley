package local.valley.voice.sync

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import local.valley.voice.asr.AsrEngineMode
import local.valley.voice.text.EffectiveAliasEntry
import local.valley.voice.text.EffectiveDictionarySnapshot
import java.security.MessageDigest
import java.util.UUID

/**
 * 移动端持久化状态仓库，由本地 SQLite (valley_sync.db，排除系统备份) 驱动。
 * 连接 ValleyAccessibilityService、SyncWorkerClient 与 Jetpack Compose 界面。
 */
object ValleyMobileRepository {
    const val DEVICE_ID = "android-findx9"

    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private var db: ValleySyncDatabase? = null

    private val starterDictionary = EffectiveDictionarySnapshot(
        version = 1L,
        updatedAtEpochMs = 0L,
        entries = listOf(
            EffectiveAliasEntry("GitHub", listOf("git hub", "github")),
            EffectiveAliasEntry("Markdown", listOf("mark down", "markdown")),
            EffectiveAliasEntry("TypeScript", listOf("type script", "typescript")),
            EffectiveAliasEntry("DeepSeek-V4-Flash", listOf("deep seek flash")),
        ),
    )

    private val syncReducer = SyncStateReducer().apply {
        applyEffectiveDictionary(starterDictionary)
    }

    private val _mode = MutableStateFlow(DictationMode.FAITHFUL)
    val mode: StateFlow<DictationMode> = _mode.asStateFlow()

    private val _offlineMode = MutableStateFlow(false)
    val offlineMode: StateFlow<Boolean> = _offlineMode.asStateFlow()

    private val _history = MutableStateFlow<List<AllowlistedHistoryPayload>>(emptyList())
    val history: StateFlow<List<AllowlistedHistoryPayload>> = _history.asStateFlow()

    private val _dictionary = MutableStateFlow(syncReducer.dictionarySnapshot)
    val dictionary: StateFlow<EffectiveDictionarySnapshot> = _dictionary.asStateFlow()

    private val _cursorState = MutableStateFlow(syncReducer.cursorState)
    val cursorState: StateFlow<SyncCursorState> = _cursorState.asStateFlow()

    private val _outboxCount = MutableStateFlow(0)
    val outboxCount: StateFlow<Int> = _outboxCount.asStateFlow()

    private val _asrEngineMode = MutableStateFlow(AsrEngineMode.PHASE1_FAKE_TEXT)
    val asrEngineMode: StateFlow<AsrEngineMode> = _asrEngineMode.asStateFlow()

    @Synchronized
    fun init(context: Context) {
        if (db != null) return
        val database = ValleySyncDatabase(context.applicationContext)
        db = database

        val storedDict = database.loadEffectiveDictionary()
        if (storedDict.version > 0L) {
            syncReducer.applyEffectiveDictionary(storedDict)
        } else {
            database.replaceEffectiveDictionary(starterDictionary)
            syncReducer.applyEffectiveDictionary(starterDictionary)
        }

        database.loadTombstones().forEach { syncReducer.applyRemoteTombstone(it) }
        val loadedHistory = database.loadAllHistory()
        loadedHistory.reversed().forEach { syncReducer.applyRemoteHistoryPut(it) }

        val cursor = database.loadCursorState()
        syncReducer.commitPullPage(cursor.pullCursor)
        if (cursor.deviceRevoked) {
            syncReducer.markDeviceRevoked()
        }

        _history.value = syncReducer.records().reversed()
        _dictionary.value = syncReducer.dictionarySnapshot
        _cursorState.value = syncReducer.cursorState
        _outboxCount.value = database.pendingOutbox(limit = 500).size
        database.loadAsrEngineModeName()?.let { saved ->
            runCatching { AsrEngineMode.valueOf(saved) }.getOrNull()?.let { _asrEngineMode.value = it }
        }
    }

    fun currentAsrEngineMode(): AsrEngineMode = _asrEngineMode.value

    @Synchronized
    fun setAsrEngineMode(next: AsrEngineMode) {
        _asrEngineMode.value = next
        db?.saveAsrEngineModeName(next.name)
    }

    fun currentMode(): DictationMode = _mode.value

    fun setMode(next: DictationMode) {
        _mode.value = next
    }

    fun isOfflineMode(): Boolean = _offlineMode.value

    fun setOfflineMode(offline: Boolean) {
        _offlineMode.value = offline
    }

    fun effectiveDictionary(): EffectiveDictionarySnapshot = _dictionary.value

    @Synchronized
    fun addLocalDictionaryEntry(canonical: String, alias: String) {
        val cleanCan = canonical.trim()
        if (cleanCan.isEmpty()) return
        val cleanAlias = alias.trim()
        val cur = _dictionary.value
        val mutable = cur.entries.toMutableList()
        val idx = mutable.indexOfFirst { it.canonical.equals(cleanCan, ignoreCase = true) }
        if (idx >= 0) {
            val prev = mutable[idx]
            val merged = if (cleanAlias.isNotEmpty() && !prev.aliases.contains(cleanAlias) && !cleanAlias.equals(prev.canonical, ignoreCase = true)) {
                prev.aliases + cleanAlias
            } else {
                prev.aliases
            }
            mutable[idx] = prev.copy(aliases = merged)
        } else {
            mutable.add(0, EffectiveAliasEntry(cleanCan, if (cleanAlias.isNotEmpty()) listOf(cleanAlias) else emptyList()))
        }
        val next = EffectiveDictionarySnapshot(
            version = cur.version + 1L,
            updatedAtEpochMs = System.currentTimeMillis(),
            entries = mutable,
        )
        syncReducer.applyEffectiveDictionary(next)
        db?.replaceEffectiveDictionary(next)
        _dictionary.value = syncReducer.dictionarySnapshot
    }

    @Synchronized
    fun appendLocalHistory(record: AllowlistedHistoryPayload) {
        if (syncReducer.isTombstoned(record.recordUuid)) return
        syncReducer.applyRemoteHistoryPut(record)
        db?.let { database ->
            database.upsertHistoryIfNotTombstoned(record)
            database.enqueueOutbox(
                OutboxItem(
                    opId = "op_${UUID.randomUUID()}",
                    opaqueRecordKey = opaqueRecordKey(record.recordUuid),
                    kind = "history_put",
                    payloadJson = json.encodeToString(record),
                    createdAtMs = record.createdAtEpochMs,
                ),
            )
            _outboxCount.value = database.pendingOutbox(limit = 500).size
        }
        _history.value = syncReducer.records().reversed()
    }

    @Synchronized
    fun deleteHistory(recordUuid: String) {
        val existingSource = syncReducer.records().find { it.recordUuid == recordUuid }?.sourceDeviceId ?: DEVICE_ID
        val now = System.currentTimeMillis()
        syncReducer.applyRemoteTombstone(recordUuid)
        db?.let { database ->
            database.recordTombstone(
                recordUuid = recordUuid,
                sourceDeviceId = existingSource,
                actorDeviceId = DEVICE_ID,
                deletedAtMs = now,
            )
            val payload = HistoryTombstonePayload(
                recordUuid = recordUuid,
                sourceDeviceId = existingSource,
                actorDeviceId = DEVICE_ID,
                deletedAtEpochMs = now,
            )
            database.enqueueOutbox(
                OutboxItem(
                    opId = "op_${UUID.randomUUID()}",
                    opaqueRecordKey = opaqueRecordKey(recordUuid),
                    kind = "history_tombstone",
                    payloadJson = json.encodeToString(payload),
                    createdAtMs = now,
                ),
            )
            _outboxCount.value = database.pendingOutbox(limit = 500).size
        }
        _history.value = syncReducer.records().reversed()
    }

    @Synchronized
    fun pendingOutbox(limit: Int = 50): List<OutboxItem> =
        db?.pendingOutbox(limit) ?: emptyList()

    @Synchronized
    fun ackOutboxOps(opIds: List<String>) {
        val database = db ?: return
        opIds.forEach { database.ackOutboxOp(it) }
        _outboxCount.value = database.pendingOutbox(limit = 500).size
    }

    @Synchronized
    fun applyPulledBatch(
        puts: List<AllowlistedHistoryPayload>,
        tombstones: List<HistoryTombstonePayload>,
        dictionarySnapshot: EffectiveDictionarySnapshot?,
        nextPullCursor: Long,
    ) {
        tombstones.forEach { tomb ->
            syncReducer.applyRemoteTombstone(tomb.recordUuid)
            db?.recordTombstone(tomb.recordUuid, tomb.sourceDeviceId, tomb.actorDeviceId, tomb.deletedAtEpochMs)
        }
        puts.forEach { put ->
            syncReducer.applyRemoteHistoryPut(put)
            db?.upsertHistoryIfNotTombstoned(put)
        }
        if (dictionarySnapshot != null) {
            syncReducer.applyEffectiveDictionary(dictionarySnapshot)
            db?.replaceEffectiveDictionary(dictionarySnapshot)
            _dictionary.value = syncReducer.dictionarySnapshot
        }
        syncReducer.commitPullPage(nextPullCursor)
        db?.commitPullCursor(nextPullCursor)
        _history.value = syncReducer.records().reversed()
        _cursorState.value = syncReducer.cursorState
    }

    private fun opaqueRecordKey(recordUuid: String): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(recordUuid.toByteArray(Charsets.UTF_8))
        return "rk_" + digest.take(8).joinToString("") { "%02x".format(it) }
    }
}
