package local.valley.voice.sync

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import local.valley.voice.text.EffectiveAliasEntry
import local.valley.voice.text.EffectiveDictionarySnapshot

@Serializable
data class OutboxItem(
    val opId: String,
    val opaqueRecordKey: String,
    val kind: String,
    val payloadJson: String,
    val createdAtMs: Long,
)

/**
 * 本地 SQLite 持久化层（数据库名 valley_sync.db，已在 backup_rules.xml 与 data_extraction_rules.xml 排除备份）。
 * 负责持久化：听写历史记录、墓碑集合、只读有效词表、待推 Outbox 与独立 pull_cursor。
 */
class ValleySyncDatabase(context: Context) : SQLiteOpenHelper(
    context.applicationContext,
    DB_NAME,
    null,
    DB_VERSION,
) {
    private val json = Json { ignoreUnknownKeys = true }

    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS history_records (
              record_uuid TEXT PRIMARY KEY,
              text TEXT NOT NULL,
              created_at_ms INTEGER NOT NULL,
              mode TEXT NOT NULL,
              source_device_id TEXT NOT NULL
            )
            """.trimIndent(),
        )
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS history_tombstones (
              record_uuid TEXT PRIMARY KEY,
              source_device_id TEXT NOT NULL,
              actor_device_id TEXT NOT NULL,
              deleted_at_ms INTEGER NOT NULL
            )
            """.trimIndent(),
        )
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS effective_dictionary (
              canonical TEXT PRIMARY KEY,
              aliases_json TEXT NOT NULL
            )
            """.trimIndent(),
        )
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS sync_outbox (
              op_id TEXT PRIMARY KEY,
              opaque_record_key TEXT NOT NULL,
              kind TEXT NOT NULL,
              payload_json TEXT NOT NULL,
              created_at_ms INTEGER NOT NULL
            )
            """.trimIndent(),
        )
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS sync_meta (
              meta_key TEXT PRIMARY KEY,
              meta_value TEXT NOT NULL
            )
            """.trimIndent(),
        )
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) {
        onCreate(db)
    }

    fun loadAllHistory(): List<AllowlistedHistoryPayload> {
        val list = mutableListOf<AllowlistedHistoryPayload>()
        readableDatabase.rawQuery(
            "SELECT record_uuid, text, created_at_ms, mode, source_device_id FROM history_records ORDER BY created_at_ms DESC",
            null,
        ).use { c ->
            while (c.moveToNext()) {
                val mode = runCatching { DictationMode.valueOf(c.getString(3)) }.getOrDefault(DictationMode.FAITHFUL)
                list.add(
                    AllowlistedHistoryPayload(
                        recordUuid = c.getString(0),
                        text = c.getString(1),
                        createdAtEpochMs = c.getLong(2),
                        mode = mode,
                        sourceDeviceId = c.getString(4),
                    ),
                )
            }
        }
        return list
    }

    fun loadTombstones(): Set<String> {
        val set = HashSet<String>()
        readableDatabase.rawQuery("SELECT record_uuid FROM history_tombstones", null).use { c ->
            while (c.moveToNext()) set.add(c.getString(0))
        }
        return set
    }

    fun upsertHistoryIfNotTombstoned(record: AllowlistedHistoryPayload) {
        val db = writableDatabase
        db.beginTransaction()
        try {
            val isDeleted = db.rawQuery(
                "SELECT 1 FROM history_tombstones WHERE record_uuid = ? LIMIT 1",
                arrayOf(record.recordUuid),
            ).use { it.moveToFirst() }
            if (!isDeleted) {
                val values = ContentValues().apply {
                    put("record_uuid", record.recordUuid)
                    put("text", record.text)
                    put("created_at_ms", record.createdAtEpochMs)
                    put("mode", record.mode.name)
                    put("source_device_id", record.sourceDeviceId)
                }
                db.insertWithOnConflict("history_records", null, values, SQLiteDatabase.CONFLICT_IGNORE)
            }
            db.setTransactionSuccessful()
        } finally {
            db.endTransaction()
        }
    }

    fun recordTombstone(recordUuid: String, sourceDeviceId: String, actorDeviceId: String, deletedAtMs: Long) {
        val db = writableDatabase
        db.beginTransaction()
        try {
            db.delete("history_records", "record_uuid = ?", arrayOf(recordUuid))
            val values = ContentValues().apply {
                put("record_uuid", recordUuid)
                put("source_device_id", sourceDeviceId)
                put("actor_device_id", actorDeviceId)
                put("deleted_at_ms", deletedAtMs)
            }
            db.insertWithOnConflict("history_tombstones", null, values, SQLiteDatabase.CONFLICT_REPLACE)
            db.setTransactionSuccessful()
        } finally {
            db.endTransaction()
        }
    }

    fun enqueueOutbox(item: OutboxItem) {
        val values = ContentValues().apply {
            put("op_id", item.opId)
            put("opaque_record_key", item.opaqueRecordKey)
            put("kind", item.kind)
            put("payload_json", item.payloadJson)
            put("created_at_ms", item.createdAtMs)
        }
        writableDatabase.insertWithOnConflict("sync_outbox", null, values, SQLiteDatabase.CONFLICT_IGNORE)
    }

    fun pendingOutbox(limit: Int = 50): List<OutboxItem> {
        val list = mutableListOf<OutboxItem>()
        readableDatabase.rawQuery(
            "SELECT op_id, opaque_record_key, kind, payload_json, created_at_ms FROM sync_outbox ORDER BY created_at_ms ASC LIMIT ?",
            arrayOf(limit.toString()),
        ).use { c ->
            while (c.moveToNext()) {
                list.add(
                    OutboxItem(
                        opId = c.getString(0),
                        opaqueRecordKey = c.getString(1),
                        kind = c.getString(2),
                        payloadJson = c.getString(3),
                        createdAtMs = c.getLong(4),
                    ),
                )
            }
        }
        return list
    }

    fun ackOutboxOp(opId: String) {
        writableDatabase.delete("sync_outbox", "op_id = ?", arrayOf(opId))
    }

    fun replaceEffectiveDictionary(snapshot: EffectiveDictionarySnapshot) {
        val db = writableDatabase
        db.beginTransaction()
        try {
            val currentVersion = getMetaLong(db, META_DICT_VERSION, 0L)
            if (snapshot.version > currentVersion) {
                db.delete("effective_dictionary", null, null)
                for (entry in snapshot.entries) {
                    val values = ContentValues().apply {
                        put("canonical", entry.canonical)
                        put("aliases_json", json.encodeToString(entry.aliases))
                    }
                    db.insertWithOnConflict("effective_dictionary", null, values, SQLiteDatabase.CONFLICT_REPLACE)
                }
                putMeta(db, META_DICT_VERSION, snapshot.version.toString())
                putMeta(db, META_DICT_UPDATED_MS, snapshot.updatedAtEpochMs.toString())
            }
            db.setTransactionSuccessful()
        } finally {
            db.endTransaction()
        }
    }

    fun loadEffectiveDictionary(): EffectiveDictionarySnapshot {
        val db = readableDatabase
        val version = getMetaLong(db, META_DICT_VERSION, 0L)
        val updatedMs = getMetaLong(db, META_DICT_UPDATED_MS, 0L)
        val entries = mutableListOf<EffectiveAliasEntry>()
        db.rawQuery("SELECT canonical, aliases_json FROM effective_dictionary ORDER BY canonical ASC", null).use { c ->
            while (c.moveToNext()) {
                val aliases = runCatching { json.decodeFromString<List<String>>(c.getString(1)) }.getOrDefault(emptyList())
                entries.add(EffectiveAliasEntry(canonical = c.getString(0), aliases = aliases))
            }
        }
        return EffectiveDictionarySnapshot(version = version, updatedAtEpochMs = updatedMs, entries = entries)
    }

    fun loadCursorState(): SyncCursorState {
        val db = readableDatabase
        return SyncCursorState(
            pullCursor = getMetaLong(db, META_PULL_CURSOR, 0L),
            effectiveDictVersion = getMetaLong(db, META_DICT_VERSION, 0L),
            deviceRevoked = getMetaLong(db, META_DEVICE_REVOKED, 0L) == 1L,
        )
    }

    fun commitPullCursor(nextCursor: Long) {
        val db = writableDatabase
        val current = getMetaLong(db, META_PULL_CURSOR, 0L)
        if (nextCursor > current) {
            putMeta(db, META_PULL_CURSOR, nextCursor.toString())
        }
    }

    fun loadAsrEngineModeName(): String? =
        readableDatabase.rawQuery(
            "SELECT meta_value FROM sync_meta WHERE meta_key = ? LIMIT 1",
            arrayOf(META_ASR_ENGINE_MODE),
        ).use { c -> if (c.moveToFirst()) c.getString(0) else null }

    fun saveAsrEngineModeName(modeName: String) {
        putMeta(writableDatabase, META_ASR_ENGINE_MODE, modeName)
    }

    private fun getMetaLong(db: SQLiteDatabase, key: String, fallback: Long): Long =
        db.rawQuery("SELECT meta_value FROM sync_meta WHERE meta_key = ? LIMIT 1", arrayOf(key)).use { c ->
            if (c.moveToFirst()) c.getString(0).toLongOrNull() ?: fallback else fallback
        }

    private fun putMeta(db: SQLiteDatabase, key: String, value: String) {
        val values = ContentValues().apply {
            put("meta_key", key)
            put("meta_value", value)
        }
        db.insertWithOnConflict("sync_meta", null, values, SQLiteDatabase.CONFLICT_REPLACE)
    }

    companion object {
        const val DB_NAME = "valley_sync.db"
        private const val DB_VERSION = 1
        private const val META_PULL_CURSOR = "pull_cursor"
        private const val META_DICT_VERSION = "effective_dict_version"
        private const val META_DICT_UPDATED_MS = "effective_dict_updated_ms"
        private const val META_DEVICE_REVOKED = "device_revoked"
        private const val META_ASR_ENGINE_MODE = "asr_engine_mode"
    }
}
