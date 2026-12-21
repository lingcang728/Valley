package local.valley.voice.sync

import kotlinx.serialization.Serializable
import local.valley.voice.text.EffectiveDictionarySnapshot

@Serializable
enum class DictationMode {
    FAITHFUL,
    DEEP,
}

/**
 * 严格白名单同步载荷：绝不包含 meta_json、前台窗口、诊断日志或 API Key。
 */
@Serializable
data class AllowlistedHistoryPayload(
    val recordUuid: String,
    val text: String,
    val createdAtEpochMs: Long,
    val mode: DictationMode,
    val sourceDeviceId: String,
)

@Serializable
data class HistoryTombstonePayload(
    val recordUuid: String,
    val sourceDeviceId: String,
    val actorDeviceId: String,
    val deletedAtEpochMs: Long,
)

data class SyncCursorState(
    val pullCursor: Long = 0L,
    val effectiveDictVersion: Long = 0L,
    val deviceRevoked: Boolean = false,
)

interface DeviceCredentialVault {
    fun hasDeepSeekApiKey(): Boolean
    fun hasDeviceSyncToken(): Boolean
    fun hasContentEncryptionKey(): Boolean
    fun storeDeepSeekApiKey(apiKey: String)
    fun clearDeepSeekApiKey()
    fun revokeSyncCredentials()
}

/**
 * 纯逻辑同步状态机：
 * - 墓碑不可复活（删除后任何旧写均忽略）；
 * - pull_cursor 仅随 pull 分页推进，绝不拿 push server_rev 覆盖；
 * - 有效词表仅按更高 version 原子替换。
 */
class SyncStateReducer {
    private val recordsById = LinkedHashMap<String, AllowlistedHistoryPayload>()
    private val tombstones = HashSet<String>()

    var dictionarySnapshot: EffectiveDictionarySnapshot = EffectiveDictionarySnapshot(
        version = 0L,
        updatedAtEpochMs = 0L,
        entries = emptyList(),
    )
        private set

    var cursorState: SyncCursorState = SyncCursorState()
        private set

    fun records(): List<AllowlistedHistoryPayload> = recordsById.values.toList()

    fun isTombstoned(recordUuid: String): Boolean = tombstones.contains(recordUuid)

    fun applyRemoteTombstone(recordUuid: String) {
        tombstones.add(recordUuid)
        recordsById.remove(recordUuid)
    }

    fun applyRemoteHistoryPut(record: AllowlistedHistoryPayload) {
        if (tombstones.contains(record.recordUuid)) return
        if (!recordsById.containsKey(record.recordUuid)) {
            recordsById[record.recordUuid] = record
        }
    }

    fun applyEffectiveDictionary(snapshot: EffectiveDictionarySnapshot) {
        if (snapshot.version > dictionarySnapshot.version) {
            dictionarySnapshot = snapshot
            cursorState = cursorState.copy(effectiveDictVersion = snapshot.version)
        }
    }

    fun commitPullPage(nextPullCursor: Long) {
        if (nextPullCursor > cursorState.pullCursor) {
            cursorState = cursorState.copy(pullCursor = nextPullCursor)
        }
    }

    fun markDeviceRevoked() {
        cursorState = cursorState.copy(deviceRevoked = true)
    }
}
