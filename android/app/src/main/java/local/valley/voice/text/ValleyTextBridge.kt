package local.valley.voice.text

import kotlinx.serialization.Serializable

@Serializable
data class EffectiveAliasEntry(
    val canonical: String,
    val aliases: List<String>,
)

@Serializable
data class EffectiveDictionarySnapshot(
    val version: Long,
    val updatedAtEpochMs: Long,
    val entries: List<EffectiveAliasEntry>,
)

/**
 * 移动端文本后处理桥接：口头语清理、口语点号归一化、1.2s 重叠去重、版本化只读有效词表匹配。
 */
object ValleyTextBridge {
    private val leadingFillerRegex = Regex("^(?:(?:嗯|呃|啊|那个|就是)[，,、\\s]*)+")
    private val spokenDotRegex = Regex("([a-zA-Z0-9_-]+)\\s*点\\s*([a-zA-Z]{2,5})\\b")
    private val stutterRegex = Regex("(在|我|这|那|就|把)\\1{2,}")

    fun normalize(raw: String): String {
        var out = raw.trim()
        out = leadingFillerRegex.replace(out, "")
        out = spokenDotRegex.replace(out, "$1.$2")
        out = stutterRegex.replace(out, "$1")
        return out.replace(Regex("\\s+"), " ").trim()
    }

    fun dropOverlap(previous: String, next: String): String {
        val a = previous.trimEnd()
        val b = next.trimStart()
        if (a.isEmpty() || b.isEmpty()) return b
        val maxLen = minOf(a.length, b.length, 32)
        for (len in maxLen downTo 2) {
            if (a.endsWith(b.substring(0, len))) {
                return b.substring(len).trimStart('，', ',', '、', ' ')
            }
        }
        return b
    }

    fun applyEffectiveDictionary(text: String, snapshot: EffectiveDictionarySnapshot): String {
        if (text.isEmpty() || snapshot.entries.isEmpty()) return text
        var result = text
        for (entry in snapshot.entries) {
            for (alias in entry.aliases.sortedByDescending { it.length }) {
                if (alias.isBlank()) continue
                val regex = Regex(Regex.escape(alias), RegexOption.IGNORE_CASE)
                result = regex.replace(result, entry.canonical)
            }
        }
        return result
    }
}
